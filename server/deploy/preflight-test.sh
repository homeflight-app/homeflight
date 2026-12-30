#!/usr/bin/env bash
# Runs preflight.sh on copies of these files, each with one thing wrong. check.sh runs it, with a false
# podman; with a caddy binary as argument, that one reads the Caddyfile.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
CADDY=${1:+$(readlink -f "$1")}
export CADDY
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
cat >"$work/bin/podman" <<'SH'
#!/usr/bin/env bash
if [ "$1 $2" = "unshare stat" ]; then echo "$OWNER"; exit; fi
case "$*" in *" docker.io/library/caddy:2@sha256:"*" caddy adapt "*) ;; *) exit 9 ;; esac
[ -n "$CADDY" ] || { ! grep -q nonsense Caddyfile; exit; }
while [ $# -gt 0 ]; do
    if [ "$1" = -e ]; then export "${2?}"; fi
    shift
done
exec "$CADDY" adapt --config Caddyfile --adapter caddyfile
SH
cat >"$work/bin/dpkg-query" <<'SH'
#!/usr/bin/env bash
[ -n "$PASST" ] || exit 1
printf %s "$PASST"
SH
chmod +x "$work/bin/podman" "$work/bin/dpkg-query"
export OWNER=65532
export PASST=0.0~git20261223.4f22a85-1

fails=0
try() { # what-is-tried expected-status command-that-changes-the-copy
    local status=0
    rm -rf "$work/deploy"
    mkdir "$work/deploy"
    cp "$here"/{preflight.sh,Caddyfile,compose.yaml,hf-relay.toml,hf-push.toml} "$work/deploy/"
    sed 's/^HF_PUSH_KEYS_HEX=$/HF_PUSH_KEYS_HEX=00/' "$here/env.example" >"$work/deploy/.env"
    chmod 600 "$work/deploy/.env"
    git -C "$work/deploy" init -q
    git -C "$work/deploy" add Caddyfile compose.yaml hf-relay.toml hf-push.toml
    git -C "$work/deploy" -c user.name=t -c user.email=t@t.test commit -q --no-verify -m t
    (cd "$work/deploy" && eval "$3")
    PATH="$work/bin:$PATH" "$work/deploy/preflight.sh" >"$work/out" 2>&1 || status=$?
    if [ "$status" != "$2" ]; then
        echo "preflight-test: $1: ended with $status, not $2" >&2
        cat "$work/out" >&2
        fails=1
    fi
}
commit='git -c user.name=t -c user.email=t@t.test commit -qa --no-verify -m u'
try "the files as they are" 0 :
try "a name missing from .env" 1 "sed -i /^HF_ACME_CA=/d .env"
try "no .env" 1 "rm .env"
try "the mailbox on in .env" 1 "echo HF_RELAY__MAILBOX__ENABLED=true >>.env"
try "a comment about the mailbox" 0 "echo '# no mailbox' >>.env"
try "the mailbox on in hf-relay.toml" 1 "sed -i 's/^enabled = false/enabled = true/' hf-relay.toml; $commit"
try "a file edited on the machine" 1 "echo '# mine' >>compose.yaml"
own='mkdir local; cp hf-push.toml local'
try "a file of its own that is not there" 1 "echo HF_PUSH_TOML=./local/none.toml >>.env"
closed='mkdir -m 700 secrets; install -m 600 /dev/null secrets/push_secret'
try "closed secrets" 0 "$closed"
try "a folder of secrets that others enter" 1 "$closed; chmod 755 secrets"
try "a secret that others read" 1 "$closed; chmod 644 secrets/push_secret"
try "a secret that the group reads" 1 "$closed; chmod 640 secrets/push_secret"
OWNER=0 try "a secret that the containers cannot read" 1 "$closed"
try "a .env that others read" 1 "chmod 644 .env"
apple="$closed; install -m 600 /dev/null secrets/apns_key.p8"
try "keys of Apple without the ids" 1 "$apple"
try "keys of Apple with the ids" 0 "$own; $apple; sed -i s/REPLACE_/x/ local/hf-push.toml; echo HF_PUSH_TOML=./local/hf-push.toml >>.env"
try "a name for the page" 0 "echo HF_SITE=example.org >>.env"
try "a page without the ids of the apps" 1 "mkdir -p local/w; echo REPLACE_X >local/w/a; printf 'HF_SITE=example.org\nHF_WELL_KNOWN=./local/w\n' >>.env"
finished="mkdir -p local/site/privacy; echo ok >local/site/privacy/index.html; printf 'HF_SITE=example.org\nHF_SITE_FILES=./local/site\n' >>.env"
try "a finished site" 0 "$finished"
try "a site with placeholders" 1 "$finished; echo REPLACE_X >local/site/privacy/index.html"
try "a finished site that is not there" 1 "$finished; rm -r local/site"
try "a Caddyfile with an error" 1 "printf 'nonsense {\n\tnonsense\n}\n' >>Caddyfile; $commit"
PASST=0.0~git20250503.587980c-2+deb13u1 try "Debian 13's own pasta" 1 :
PASST=0.0~git20260728.f8df3f1-1~bpo13+1 try "the pasta of July 2026" 1 :
PASST=0.0~git20270110.0000000-1~bpo13+1 try "a later pasta" 0 :
PASST='' try "no pasta" 1 :
[ "$fails" = 0 ] || exit 1
echo "preflight-test: ok"
