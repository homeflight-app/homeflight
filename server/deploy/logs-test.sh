#!/usr/bin/env bash
# T-LOG-1 for Caddy: runs the real Caddyfile with an upstream that answers 502 and then without one,
# and fails when Caddy's output names who asked or for what. Usage: ./logs-test.sh <caddy binary>, of
# the version compose.yaml pins (2.11.9). Needs curl, openssl and python3; leaves nothing behind.
#
# Only what cannot be had here is replaced: the ports, and Let's Encrypt by a throwaway certificate.
set -euo pipefail
cd "$(dirname "$0")"
caddy=${1:?usage: logs-test.sh <caddy binary>}
caddy=$(readlink -f "$caddy")
work=$(mktemp -d)
pids=()
trap 'kill "${pids[@]}" 2>/dev/null || true; wait 2>/dev/null || true; rm -rf "$work"' EXIT

read -r https http relay client < <(python3 -I - <<'PY'
import socket
held = [socket.socket() for _ in range(3)]
for s in held:
    s.bind(("127.0.0.1", 0))
# The client's address must not be loopback's, which is also that of the relay. No packet is sent.
probe = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
probe.connect(("192.0.2.1", 9))
print(*(s.getsockname()[1] for s in held), probe.getsockname()[0])
PY
)
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 1 -subj /CN=relay.test \
    -addext 'subjectAltName=DNS:relay.test,DNS:iroh.relay.test' \
    -keyout "$work/key.pem" -out "$work/cert.pem" 2>/dev/null
python3 -I - "$work" "$http" "$https" "$relay" <<'PY'
import pathlib, re, sys
work, http, https, relay = sys.argv[1:]
text = pathlib.Path("Caddyfile").read_text()
text, n = re.subn(r"issuer acme \{.*?\n\t\t\}", "", text, flags=re.S)
assert n == 2, "the ACME blocks moved"
text = text.replace("\ttls {", f"\ttls {work}/cert.pem {work}/key.pem {{")
text = text.replace("127.0.0.1:8080", f"127.0.0.1:{relay}")
text = text.replace("\tadmin off\n", f"\tadmin off\n\thttp_port {http}\n\thttps_port {https}\n", 1)
pathlib.Path(work, "Caddyfile").write_text(text)
PY

python3 -I - "$relay" <<'PY' &
import http.server, sys
class Refuses(http.server.BaseHTTPRequestHandler):
    def answer(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        self.send_response(502)
        self.send_header("HF-Quota-Status", "leaked-answer-header")
        self.send_header("Content-Length", "0")
        self.end_headers()
    do_GET = do_POST = do_PUT = answer
    def log_message(self, *_):
        pass
http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), Refuses).serve_forever()
PY
upstream=$!
pids+=("$upstream")
HF_DOMAIN=relay.test HF_ORIGIN=https://relay.test HF_IROH_ORIGIN=https://iroh.relay.test \
    HF_CADDY_CA=https://ca.test XDG_DATA_HOME="$work" XDG_CONFIG_HOME="$work" \
    "$caddy" run --config "$work/Caddyfile" --adapter caddyfile >"$work/log" 2>&1 &
pids+=("$!")

mailbox=5ec2e7000000000000000000000000aa
ask() { # host path expected-status
    local status
    status=$(curl -sk --max-time 10 --resolve "$1:$https:$client" \
        -X POST -d body -H 'HF-Token: leaked-token' -H 'HF-Key: leaked-key' -H 'HF-Sig: leaked-sig' \
        -A leaked-agent -o /dev/null -w '%{http_code}' "https://$1:$https$2") || true
    if [ "$status" != "$3" ]; then
        echo "logs-test: https://$1$2 answered $status, not $3" >&2
        cat "$work/log" >&2
        exit 1
    fi
}
for _ in $(seq 50); do
    curl -sk --resolve "relay.test:$https:$client" -o /dev/null "https://relay.test:$https/" && break
    sleep 0.1
done
ask relay.test "/v1/wake/$mailbox" 502 # the relay's own 502 (push-failed, peer-gone)
# A client that resets the connection in the middle of its body: its address is then in the error's text.
python3 -I - "$client" "$https" "$mailbox" <<'PY'
import socket, ssl, struct, sys, time
host, port, mailbox = sys.argv[1:]
context = ssl._create_unverified_context()
for path in (f"/v1/pipe/{mailbox}/{mailbox}/0", "/v1/leaked"):
    raw = socket.create_connection((host, int(port)))
    raw.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
    tls = context.wrap_socket(raw, server_hostname="relay.test")
    tls.sendall(f"PUT {path} HTTP/1.1\r\nHost: relay.test\r\nHF-Token: leaked\r\n"
                "Content-Length: 1000000\r\n\r\nxxx".encode())
    time.sleep(0.3)
    tls.close()
PY
kill "$upstream"
wait "$upstream" 2>/dev/null || true
ask relay.test "/v1/wake/$mailbox" 502 # the relay is restarting
ask iroh.relay.test "/relay?$mailbox" 502
printf 'leaked-garbage\r\n\r\n' | timeout 5 openssl s_client -quiet -connect "$client:$https" \
    -servername relay.test >/dev/null 2>&1 || true
curl -s --max-time 5 -A leaked-agent -H 'Host: relay.test' -o /dev/null \
    "http://$client:$http/.well-known/acme-challenge/leaked"
sleep 0.5

if [ -n "${LOGS_TEST_SHOW:-}" ]; then cat "$work/log"; fi
found=0
for secret in "$mailbox" leaked "$client" /v1/wake remote_ip client_ip; do
    if grep -q -F -i -- "$secret" "$work/log"; then
        echo "logs-test: Caddy wrote $secret" >&2
        found=1
    fi
done
# What broke must still be seen, or the log is of no use.
if ! grep -q '"status":502' "$work/log"; then
    echo "logs-test: Caddy did not say that requests end in 502" >&2
    found=1
fi
[ "$found" = 0 ] || exit 1
echo "logs-test: ok"
