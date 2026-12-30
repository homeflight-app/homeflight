#!/usr/bin/env bash
# Copies the certificate and key Caddy obtained for iroh.<HF_DOMAIN> from Caddy's data volume
# into the directory iroh-relay mounts at /run/tls (HF_TLS_DIR, default ./tls, as iroh.crt and
# iroh.key), and restarts only iroh-relay when they changed. Caddy renews the certificate;
# iroh-cert.timer runs this script daily and 2 minutes after boot.
#
# Run as homeflight, in this directory, where .env holds HF_DOMAIN (and HF_TLS_DIR if changed).
# For tests, IROH_CERT_SRC=<dir> replaces Caddy's data volume with a fake data directory (the
# directory Caddy mounts at /data, holding caddy/certificates/...): podman is not called and
# iroh-relay is not restarted, so only the copy logic and its message are exercised.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)

read_env() {
    if [ -f "$here/.env" ]; then
        sed -n "s/^$1=//p" "$here/.env" | tail -n 1
    fi
}

domain=${HF_DOMAIN:-$(read_env HF_DOMAIN)}
: "${domain:?iroh-cert: set HF_DOMAIN in .env or the environment}"
name="iroh.$domain"

tls_dir=${HF_TLS_DIR:-$(read_env HF_TLS_DIR)}
tls_dir=${tls_dir:-./tls}
case $tls_dir in
    /*) ;;
    *) tls_dir="$here/$tls_dir" ;;
esac

find_caddy_certificates() {
    local volumes mount
    volumes=$(podman volume ls --format '{{.Name}}' | grep '_caddy_data$' || true)
    if [ -z "$volumes" ]; then
        echo "iroh-cert: no Caddy data volume found; start Caddy first (podman-compose up -d caddy)" >&2
        exit 1
    fi
    if [ "$(printf '%s\n' "$volumes" | wc -l)" -ne 1 ]; then
        echo "iroh-cert: several Caddy data volumes found; keep only the one in use" >&2
        exit 1
    fi
    mount=$(podman volume inspect "$volumes" --format '{{.Mountpoint}}')
    printf '%s\n' "$mount/caddy/certificates"
}

test_mode=0
if [ -n "${IROH_CERT_SRC:-}" ]; then
    test_mode=1
    cert_root="$IROH_CERT_SRC/caddy/certificates"
else
    cert_root=$(find_caddy_certificates)
fi

# Caddy stores certificates under certificates/<issuer>/<name>/<name>.crt; if more than one
# issuer has one, the newest wins.
src_crt=
if [ -d "$cert_root" ]; then
    src_crt=$(find "$cert_root" -type f -path "*/$name/$name.crt" -printf '%T@ %p\n' \
        | sort -n | tail -n 1 | cut -d' ' -f2- || true)
fi
if [ -z "$src_crt" ]; then
    echo "iroh-cert: Caddy has no certificate for $name yet; start Caddy and wait until it has one" >&2
    exit 1
fi
src_dir=$(dirname "$src_crt")
src_key="$src_dir/$name.key"
if [ ! -f "$src_key" ]; then
    echo "iroh-cert: $src_crt has no key next to it ($src_key)" >&2
    exit 1
fi

dst_crt="$tls_dir/iroh.crt"
dst_key="$tls_dir/iroh.key"
changed=0
if ! cmp -s "$src_crt" "$dst_crt" || ! cmp -s "$src_key" "$dst_key"; then
    changed=1
fi
if [ "$changed" = 0 ]; then
    echo "iroh-cert: unchanged"
    exit 0
fi

install -d -m 0755 "$tls_dir"
tmp_crt=$(mktemp "$tls_dir/.iroh.crt.XXXXXX")
tmp_key=$(mktemp "$tls_dir/.iroh.key.XXXXXX")
trap 'rm -f "$tmp_crt" "$tmp_key"' EXIT
cp "$src_crt" "$tmp_crt"
chmod 0644 "$tmp_crt"
cp "$src_key" "$tmp_key"
chmod 0600 "$tmp_key"
mv -f "$tmp_crt" "$dst_crt"
mv -f "$tmp_key" "$dst_key"
trap - EXIT

if [ "$test_mode" = 1 ]; then
    echo "iroh-cert: changed"
else
    (cd "$here" && podman-compose restart iroh-relay >/dev/null)
    echo "iroh-cert: changed, restarted iroh-relay"
fi
