#!/usr/bin/env bash
# Loads nftables.conf in a network namespace of its own and counts how many connections a stranger, a
# second one and an administrator hold, and that 8443/tcp opens only with port-8443.nft. No root; needs nft, ip, unshare, nsenter and python3 in PATH.
# Usage: ./nftables-test.sh [rules file]
set -euo pipefail
rules=$(readlink -f "${1:-$(dirname "$0")/nftables.conf}")
old_port=$(dirname "$(readlink -f "$0")")/port-8443.nft
if [ -z "${HF_IN_NAMESPACE:-}" ]; then
    HF_IN_NAMESPACE=1 exec unshare -Urnm --kill-child --mount-proc -pf "$(readlink -f "$0")" "$rules"
fi
ulimit -n 4096
ip link set lo up
unshare -n sleep 300 &
peer=$!
trap 'kill $(jobs -p) 2>/dev/null' EXIT
sleep 0.3
ip link add v0 type veth peer name v1
ip link set v1 netns "$peer"
# The addresses are of the rules' ADMIN_NETS and of a documentation network.
ip addr add 203.0.113.1/24 dev v0
ip addr add 198.51.100.1/24 dev v0
ip link set v0 up
there=(nsenter -n -t "$peer")
for address in 203.0.113.9 203.0.113.10 203.0.113.11 198.51.100.5; do
    "${there[@]}" ip addr add "$address/24" dev v1
done
"${there[@]}" ip link set v1 up
nft -f "$rules"

python3 -I - <<'PY' &
import selectors, socket
wait = selectors.DefaultSelector()
for port in (443, 22):
    wait.register(socket.create_server(("0.0.0.0", port), backlog=2000), selectors.EVENT_READ, "door")
while True:
    for ready, _ in wait.select():
        if ready.data == "door":
            wait.register(ready.fileobj.accept()[0], selectors.EVENT_READ, "held")
        else:
            wait.unregister(ready.fileobj)
            ready.fileobj.close()
PY
sleep 0.5

fails=0
opens() { # who from to port tries expected-held [close]
    local held
    held=$("${there[@]}" python3 -I - "${@:2}" <<'PY'
import socket, sys, time
source, to, port, tries, _, *close = sys.argv[1:]
def one(wait=0.4):
    s = socket.socket()
    s.settimeout(wait)
    s.bind((source, 0))
    s.connect((to, int(port)))
    return s
held, refused = [], 0
while len(held) < int(tries) and refused < 3:
    try:
        held.append(one())
    except OSError:
        refused += 1
print(len(held), flush=True)
if close:
    # A place given back is taken again.
    held.pop().close()
    time.sleep(1)
    one(5)
PY
    ) || { echo "nftables-test: $1: no place after one was given back" >&2; fails=1; }
    if [ "$held" != "$6" ]; then
        echo "nftables-test: $1 held $held connections, not $6" >&2
        fails=1
    fi
}
opens "a stranger" 203.0.113.9 203.0.113.1 443 700 600 close
opens "another stranger" 203.0.113.10 203.0.113.1 443 20 20
opens "an administrator" 198.51.100.5 198.51.100.1 443 700 700
opens "an administrator on SSH" 198.51.100.5 198.51.100.1 22 5 5
opens "a stranger on SSH" 203.0.113.9 203.0.113.1 22 5 0
opens "a stranger on the old port" 203.0.113.9 203.0.113.1 8443 5 0
nft -f "$old_port"
nft -f "$old_port" # twice, as at a reload
opens "a stranger on the old port, forwarded" 203.0.113.11 203.0.113.1 8443 700 600
[ "$fails" = 0 ] || exit 1
echo "nftables-test: ok"
