#!/usr/bin/env bash
# Keeps the relay's DNS records on this machine's public addresses: the IPv4 the provider's
# address-echo URL reports and the first global IPv6 from `ip -6 addr`, for HF_DOMAIN and
# iroh.HF_DOMAIN. IPv6 is optional: without DDNS_UPDATE_URL_V6, without such an address, or while the
# firewall drops IPv6, it publishes no AAAA record, which would send devices where nobody answers. It compares them with what the names resolve to and calls the provider's
# API only for a record that differs; it prints `changed` when it updated one and nothing
# otherwise. ddns.timer runs it every 5 minutes as the homeflight user.
#
# DDNS_UPDATE_URL_V4 and DDNS_UPDATE_URL_V6 are URL templates: `{name}` becomes the record
# name and `{ip}` the new address. An update is GET with `Authorization: Bearer $DDNS_TOKEN`.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)

read_env() {
    if [ -f "$here/.env" ]; then
        sed -n "s/^$1=//p" "$here/.env" | tail -n 1
    fi
}

value() {
    local v=${!1:-}
    if [ -z "$v" ]; then
        v=$(read_env "$1")
    fi
    printf '%s' "$v"
}

die() {
    echo "ddns: $1" >&2
    exit 1
}

domain=$(value HF_DOMAIN)
[ -n "$domain" ] || die "set HF_DOMAIN in .env or the environment"
echo_url=$(value DDNS_ECHO_URL_V4)
[ -n "$echo_url" ] || die "set DDNS_ECHO_URL_V4 in .env or the environment"
update_v4=$(value DDNS_UPDATE_URL_V4)
[ -n "$update_v4" ] || die "set DDNS_UPDATE_URL_V4 in .env or the environment"
update_v6=$(value DDNS_UPDATE_URL_V6)
token=$(value DDNS_TOKEN)
[ -n "$token" ] || die "set DDNS_TOKEN in .env or the environment"

ipv4=$(curl -fsS --max-time 10 "$echo_url")
ipv4=${ipv4//[[:space:]]/}
[[ $ipv4 =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]] || die "$echo_url did not return an IPv4 address"

# Whether the firewall lets IPv6 in; one that cannot be read counts as one that does not.
firewall=${DDNS_FIREWALL:-/etc/nftables.conf}
ipv6_passes() {
    [ -r "$firewall" ] && ! grep -Eq '^[[:space:]]*meta nfproto ipv6 drop' "$firewall"
}

ipv6=
if [ -n "$update_v6" ] && ipv6_passes; then
    ipv6=$(ip -6 -o addr show scope global 2>/dev/null \
        | awk '$3 == "inet6" && $0 !~ /temporary/ { split($4, a, "/"); print a[1]; exit }')
fi

resolve() { # family name; for a name without AAAA getent gives its IPv4 as ::ffff:...
    getent "ahostsv$1" "$2" 2>/dev/null | awk '$1 !~ /^::ffff:/ { print $1 }' | sort -u || true
}

update() { # template name address
    local url=${1//'{name}'/$2}
    url=${url//'{ip}'/$3}
    curl -fsS --max-time 15 -H "Authorization: Bearer $token" "$url" >/dev/null
}

names=("$domain" "iroh.$domain")
changed=0
for name in "${names[@]}"; do
    if [ "$(resolve 4 "$name")" != "$ipv4" ]; then
        update "$update_v4" "$name" "$ipv4"
        changed=1
    fi
    published=$(resolve 6 "$name")
    if [ -z "$ipv6" ]; then
        # The provider's API as used here can only set a record.
        [ -z "$published" ] || echo "ddns: $name still has an AAAA record ($published): delete it" >&2
    elif [ "$published" != "$ipv6" ]; then
        update "$update_v6" "$name" "$ipv6"
        changed=1
    fi
done

if [ "$changed" = 1 ]; then
    echo changed
fi
