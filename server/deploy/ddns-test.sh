#!/usr/bin/env bash
# Runs ddns.sh with a false `ip`, `getent` and `curl`: which records it publishes with and without
# IPv6. check.sh runs it.
set -euo pipefail
script=$(readlink -f "${1:-$(dirname "$0")/ddns.sh}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
cp "$script" "$work/ddns.sh" # beside no .env

cat >"$work/bin/ip" <<'SH'
#!/bin/sh
[ -z "$FAKE_V6" ] || echo "2: eth0    inet6 $FAKE_V6/64 scope global dynamic"
SH
# As the real one, it gives the IPv4 address in IPv6 form for a name without AAAA.
cat >"$work/bin/getent" <<'SH'
#!/bin/sh
case $1 in ahostsv4) echo "198.51.100.1 STREAM $2" ;; *) echo "${FAKE_AAAA:-::ffff:198.51.100.1} STREAM $2" ;; esac
SH
cat >"$work/bin/curl" <<'SH'
#!/bin/sh
for url; do :; done
case $url in http://echo.test) echo 198.51.100.2 ;; *) echo "$url" >>"$CALLS" ;; esac
SH
chmod +x "$work/bin/"*
echo "        meta nfproto ipv6 drop" >"$work/drops"
echo "        tcp dport 443 accept" >"$work/passes"

fails=0
expect() { # what-is-tried expected-records environment...
    local what=$1 want=$2 got
    shift 2
    : >"$work/calls"
    if ! env -i PATH="$work/bin:$PATH" CALLS="$work/calls" HF_DOMAIN=relay.test DDNS_TOKEN=t \
        DDNS_ECHO_URL_V4=http://echo.test 'DDNS_UPDATE_URL_V4=v4/{name}/{ip}' "$@" \
        "$work/ddns.sh" >"$work/out" 2>&1; then
        echo "ddns-test: $what: it failed: $(cat "$work/out")" >&2
        fails=1
        return
    fi
    got=$(tr '\n' ' ' <"$work/calls")
    if [ "$got" != "$want" ]; then
        echo "ddns-test: $what: it published '$got', not '$want'" >&2
        fails=1
    fi
}
v4="v4/relay.test/198.51.100.2 v4/iroh.relay.test/198.51.100.2 "
v6="v4/relay.test/198.51.100.2 v6/relay.test/2001:db8::7 v4/iroh.relay.test/198.51.100.2 v6/iroh.relay.test/2001:db8::7 "
url6='DDNS_UPDATE_URL_V6=v6/{name}/{ip}'
expect "no IPv6 address" "$v4" "$url6" DDNS_FIREWALL="$work/passes"
expect "no URL for AAAA" "$v4" FAKE_V6=2001:db8::7 DDNS_FIREWALL="$work/passes"
expect "a firewall that drops IPv6" "$v4" "$url6" FAKE_V6=2001:db8::7 DDNS_FIREWALL="$work/drops"
expect "a firewall nobody can read" "$v4" "$url6" FAKE_V6=2001:db8::7 DDNS_FIREWALL="$work/none"
expect "IPv6 that arrives" "$v6" "$url6" FAKE_V6=2001:db8::7 DDNS_FIREWALL="$work/passes"
expect "an AAAA left from before" "$v4" "$url6" FAKE_AAAA=2001:db8::9 DDNS_FIREWALL="$work/drops"
if ! grep -q 'relay.test still has an AAAA record' "$work/out"; then
    echo "ddns-test: it did not say that an AAAA record is left" >&2
    fails=1
fi
[ "$fails" = 0 ] || exit 1
echo "ddns-test: ok"
