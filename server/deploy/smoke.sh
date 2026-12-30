#!/usr/bin/env bash
# Smoke test of a deployment from a machine outside the server's network: checks that the relay is
# what README.md says. Usage: ./smoke.sh <origin> [--resolve host:port:addr]
# Needs curl, openssl and hf-cli in PATH. Prints one line per check and exits non-zero on the
# first failure.
set -euo pipefail

usage() {
    echo "usage: smoke.sh https://relay.<domain>[:port] [--resolve host:port:addr]" >&2
    exit 2
}

origin=
resolve=
while [ $# -gt 0 ]; do
    case "$1" in
        --resolve)
            [ $# -ge 2 ] || usage
            resolve=$2
            shift 2
            ;;
        -*)
            usage
            ;;
        *)
            [ -z "$origin" ] || usage
            origin=$1
            shift
            ;;
    esac
done

[[ $origin =~ ^https://[^/]+$ ]] || usage
host=${origin#https://}
port=443
if [[ $host == *:* ]]; then
    port=${host##*:}
    host=${host%:*}
fi

addr=
if [ -n "$resolve" ]; then
    [[ $resolve =~ ^[^:]+:[0-9]+:.+$ ]] || usage
    addr=${resolve#*:*:}
fi

ok() {
    echo "ok $1"
}

fail() {
    echo "fail $1" >&2
    exit 1
}

# curl_args holds `--resolve` for the URL just passed to for_url, when --resolve was given.
curl_args=()
for_url() {
    curl_args=()
    [ -z "$resolve" ] && return 0
    local rest hp h p scheme
    scheme=${1%%://*}
    rest=${1#*://}
    hp=${rest%%/*}
    if [[ $hp == *:* ]]; then
        h=${hp%:*}
        p=${hp##*:}
    else
        h=$hp
        if [ "$scheme" = http ]; then p=80; else p=443; fi
    fi
    curl_args=(--resolve "$h:$p:$addr")
}

host_of() { # URL -> host name without port
    local rest=${1#*://}
    rest=${rest%%/*}
    printf '%s' "${rest%%:*}"
}

get_status() { # URL -> HTTP status code; fails when there is no answer
    for_url "$1"
    curl -sS --max-time 15 "${curl_args[@]}" -o /dev/null -w '%{http_code}' "$1"
}

status_is() { # code URL
    local status
    status=$(get_status "$2") || return 1
    [ "$status" = "$1" ]
}

redirects_to() { # URL expected-origin
    local url=$1 want=$2 result status location
    for_url "$url"
    result=$(curl -sS --max-time 15 "${curl_args[@]}" -o /dev/null \
        -w '%{http_code} %{redirect_url}' "$url") || return 1
    status=${result%% *}
    location=${result#* }
    # A proxy in front of port 80 may pass only the ACME challenge and answer 404 to the rest.
    [ "$status" != 404 ] || return 0
    case $status in
        301 | 302 | 307 | 308) ;;
        *) return 1 ;;
    esac
    case $location in
        "$want" | "$want"/*) return 0 ;;
        *) return 1 ;;
    esac
}

caps=
fetch_capabilities() {
    local status
    status=$(get_status "$origin/v1/capabilities") || return 1
    [ "$status" = 200 ] || return 1
    if [ -n "$resolve" ]; then
        caps=$(hf-cli relay check "$origin" --resolve "$resolve") || return 1
    else
        caps=$(hf-cli relay check "$origin") || return 1
    fi
}

mailbox_off() {
    grep -q '"mailbox":false' <<<"$caps"
}

mailbox_route() {
    status_is 404 "$origin/v1/mailbox/x"
}

root_404() {
    status_is 404 "$origin/"
}

tls_handshake() { # openssl protocol flags, and succeeds when the handshake does
    local connect=$host:$port
    [ -z "$resolve" ] || connect=$addr:$port
    timeout 20 openssl s_client -connect "$connect" -servername "$host" \
        -verify_return_error -verify_hostname "$host" "$@" </dev/null >/dev/null 2>&1
}

tls13_accepted() {
    tls_handshake -tls1_3
}

tls12_refused() {
    ! tls_handshake -tls1_2
}

port_closed() { # port
    for_url "http://$host:$1/"
    ! curl -sS --max-time 5 "${curl_args[@]}" -o /dev/null "http://$host:$1/" 2>/dev/null
}

port_80_answers_challenge() {
    status_is 404 "http://$host/.well-known/acme-challenge/smoke-test" || return 1
    [ -n "${iroh_origin:-}" ] || return 1
    status_is 404 "http://$(host_of "$iroh_origin")/.well-known/acme-challenge/smoke-test"
}

port_80_redirects() {
    redirects_to "http://$host/" "$origin" || return 1
    [ -n "${iroh_origin:-}" ] || return 1
    redirects_to "http://$(host_of "$iroh_origin")/" "$iroh_origin"
}

iroh_origin=
iroh_answers() {
    [ -n "$iroh_origin" ] || return 1
    status_is 200 "${iroh_origin%/}/ping"
}

check() { # name command...
    local name=$1
    shift
    if "$@"; then
        ok "$name"
    else
        fail "$name"
    fi
}

check capabilities fetch_capabilities
check mailbox-off mailbox_off
check mailbox-route-404 mailbox_route
check tls-1.3-accepted tls13_accepted
check tls-1.2-refused tls12_refused
check root-404 root_404
check port-8080-closed port_closed 8080
iroh_origin=$(sed -n 's/.*"iroh_relay":"\([^"]*\)".*/\1/p' <<<"$caps")
check iroh-relay iroh_answers
check port-80-answers-challenge port_80_answers_challenge
check port-80-redirects port_80_redirects
