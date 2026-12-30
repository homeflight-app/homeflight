#!/usr/bin/env bash
# Run before `podman-compose down` when updating: says whether the services will start with the new
# files and this machine's .env. As homeflight, in this directory. It changes nothing.
set -euo pipefail
cd "$(dirname "$0")"
bad=0
problem() {
    echo "preflight: $1" >&2
    bad=1
}

value() { sed -n "s/^$1=//p" .env 2>/dev/null | tail -n 1 || true; }

for name in HF_DOMAIN HF_ORIGIN HF_IROH_ORIGIN HF_PIPE_BYTES_PER_SECOND HF_PUSH_KEYS_HEX HF_ACME_CA; do
    [ -n "$(value "$name")" ] || problem ".env does not set $name"
done
# hf-relay does not start with the server mailbox on.
if grep -qiE '^[^#]*mailbox' .env 2>/dev/null; then problem ".env changes [mailbox]"; fi
if sed -n '/^\[mailbox\]/,/^\[[^m]/p' hf-relay.toml | grep -qE '^ *enabled *= *true'; then
    problem "hf-relay.toml turns [mailbox] on"
fi
if git rev-parse HEAD >/dev/null 2>&1 && ! git diff --quiet HEAD -- .; then
    problem "these files were edited here: $(git diff --name-only HEAD -- . | tr '\n' ' ')"
fi
# The file of this machine (README, step 5), or the one git keeps.
push=$(value HF_PUSH_TOML)
push=${push:-./hf-push.toml}
if [ ! -f "$push" ]; then
    problem "there is no $push (HF_PUSH_TOML)"
elif [ -e secrets/apns_key.p8 ] || [ -e secrets/fcm_service_account.json ]; then
    if grep -q REPLACE_ "$push"; then problem "$push has no ids of your apps: phones would not be woken (README, step 5)"; fi
fi
well=$(value HF_WELL_KNOWN)
if [ -n "$(value HF_SITE)" ] && grep -qs REPLACE_ "${well:-../../site/.well-known}"/*; then
    problem "the files of ${well:-site/.well-known} say REPLACE_: links would not open the apps (README, step 5)"
fi
# Nobody else on the machine reads the secrets, and the user of the images does (README, step 5).
for file in .env secrets secrets/*; do
    [ -e "$file" ] || continue
    if [ -n "$(find -L "$file" -maxdepth 0 -perm /077)" ]; then
        problem "$file is open to others on this machine: close it (README, step 5)"
    fi
    case "$file" in secrets/*) ;; *) continue ;; esac
    if [ "$(podman unshare stat -L -c %u "$file")" != 65532 ]; then
        problem "$file does not belong to the user of the images, 65532 (README, step 5: podman unshare)"
    fi
done
files=$(value HF_SITE_FILES)
if [ -n "$(value HF_SITE)" ] && [ -n "$files" ] && { [ ! -f "$files/privacy/index.html" ] || grep -q REPLACE_ "$files/privacy/index.html"; }; then
    problem "$files (HF_SITE_FILES) is not a finished site (site/README.md)"
fi
[ -n "$(value HF_SITE)" ] || echo "preflight: no HF_SITE in .env, so the page of the invitation links is not served"
# The Caddy that compose.yaml pins reads the Caddyfile with this machine's names.
image=$(sed -n 's/^ *image: *\([^ ]*\/caddy:[^ ]*\).*/\1/p' compose.yaml)
if ! podman run --rm --network none -v ./Caddyfile:/etc/caddy/Caddyfile:ro \
    -e HF_DOMAIN="$(value HF_DOMAIN)" -e HF_ORIGIN="$(value HF_ORIGIN)" \
    -e HF_IROH_ORIGIN="$(value HF_IROH_ORIGIN)" -e HF_CADDY_CA="$(value HF_ACME_CA)" \
    -e HF_CADDY_SITE="$(s=$(value HF_SITE); echo "${s:-site.invalid}")" \
    "$image" caddy adapt --config /etc/caddy/Caddyfile --adapter caddyfile >/dev/null; then
    problem "Caddy does not accept the Caddyfile"
fi
# An older pasta stalls every connection of a client whose first SYN-ACK was lost (README, "pasta").
pasta_from=20261223
pasta=$(dpkg-query -W -f='${Version}' passt 2>/dev/null) || pasta=
day=$(sed -n 's/^[0-9.]*~git\([0-9]\{8\}\)\..*/\1/p' <<<"$pasta")
if [ -z "$day" ] || [ "$day" -lt "$pasta_from" ]; then
    problem "passt is '${pasta:-not installed}', older than $pasta_from: transfers stall (README, \"pasta\")"
fi
[ "$bad" = 0 ] || exit 1
echo "preflight: ok"
