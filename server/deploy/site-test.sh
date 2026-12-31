#!/usr/bin/env bash
# Runs the website's part of the real Caddyfile over site/ and checks that every page is served with its
# headers and nothing else of that directory is. Usage: ./site-test.sh <caddy binary> [<folder>], of the version
# compose.yaml pins (2.11.9); with a folder, that finished site (site/README.md) instead of site/. Needs curl and
# python3; leaves nothing behind.
set -euo pipefail
site=${2:+$(readlink -f "$2")}
cd "$(dirname "$0")"
caddy=$(readlink -f "${1:?usage: site-test.sh <caddy binary>}")
work=$(mktemp -d)
pid=
trap '[ -z "$pid" ] || kill "$pid" 2>/dev/null || true; wait 2>/dev/null || true; rm -rf "$work"' EXIT

port=$(python3 -I -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
cp -r "${site:-../../site}" "$work/site"
# The pictures of the steps may not be there yet: one of them.
mkdir -p "$work/site/img/en"
printf '\x89PNG\r\n\x1a\n' >"$work/site/img/en/step-1.png"
python3 -I - "$work" "$port" <<'PY'
import pathlib, re, sys
work, port = sys.argv[1:]
text = pathlib.Path("Caddyfile").read_text()
site = re.search(r"^http://\{\$HF_CADDY_SITE:site\.invalid\} \{\n.*?^\}\n", text, re.M | re.S).group()
site = site.replace("http://{$HF_CADDY_SITE:site.invalid}", f"http://homeflight.app:{port}", 1).replace("/srv/site", f"{work}/site")
pathlib.Path(work, "Caddyfile").write_text("{\n\tadmin off\n}\n" + site)
PY
XDG_DATA_HOME="$work" XDG_CONFIG_HOME="$work" \
    "$caddy" run --config "$work/Caddyfile" --adapter caddyfile >"$work/log" 2>&1 &
pid=$!

failed=0
bad() {
    echo "site-test: $*" >&2
    failed=1
}
to=127.0.0.1
get() { # path [curl options] -> status; the headers in $work/head, the body in $work/body
    : >"$work/head"
    curl -s --max-time 10 --path-as-is --resolve "homeflight.app:$port:$to" "${@:2}" \
        -D "$work/head" -o "$work/body" -w '%{http_code}' "http://homeflight.app:$port$1" || true
}
has() { grep -qiF -- "$1" "$work/head"; }
for _ in $(seq 50); do
    [ "$(get /)" = 000 ] || break
    sleep 0.1
done

security="content-security-policy: default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
secured() { # path: the headers of every answer with a page
    for header in "$security" 'strict-transport-security: max-age=31536000' 'referrer-policy: no-referrer' \
        'x-content-type-options: nosniff'; do
        has "$header" || bad "$1 has no $header"
    done
    if has 'server:'; then bad "$1 says what serves it"; fi
}

pages=0
while IFS= read -r file; do
    path=/${file#"$work/site/"}
    path=${path%index.html}
    status=$(get "$path")
    [ "$status" = 200 ] || { bad "$path answered $status, not 200"; continue; }
    pages=$((pages + 1))
    cmp -s "$file" "$work/body" || bad "$path is not its file"
    has 'content-type: text/html' || bad "$path is not text/html"
    secured "$path"
    case $path in
        /i/) has 'cache-control: no-store' || bad "$path may be kept" ;;
        *) if has 'no-store'; then bad "$path may not be kept"; fi ;;
    esac
    case $path in
        / | /i/) ;;
        *)
            status=$(get "${path%/}")
            if [ "$status" != 308 ] || ! has "location: $path"; then bad "${path%/} does not lead to $path ($status)"; fi
            ;;
    esac
done < <(find "$work/site" -name index.html -not -path '*/src/*')
[ "$pages" -ge 11 ] || bad "only $pages pages"

[ "$(get /i)" = 200 ] || bad "/i is not served"
has 'cache-control: no-store' || bad "/i may be kept"
# The invitation speaks the first language of the browser that the site has, at the same address.
speaks() { # <Accept-Language> <file of i/>
    [ "$(get /i -H "Accept-Language: $1")" = 200 ] || bad "/i is not served for $1"
    cmp -s "$work/site/i/$2" "$work/body" || bad "/i for '$1' is not $2"
    has 'vary: accept-language' || bad "/i does not say that it depends on the language"
    has 'cache-control: no-store' || bad "/i for '$1' may be kept"
    secured "/i for '$1'"
}
for tongue in es gl fr de pt it; do speaks "$tongue" "$tongue.html"; done
speaks 'de-AT,de;q=0.9,en;q=0.8' de.html
speaks 'ca-ES,ca;q=0.9,es;q=0.8,en;q=0.7' es.html
speaks 'en-GB,en;q=0.9,fr;q=0.8' index.html
speaks 'ja' index.html
speaks '*' index.html

# A page that is not there: the status stays, in the language of the address or else of the browser.
lost() { # <path> <Accept-Language> <file>
    status=$(get "$1" -H "Accept-Language: $2")
    [ "$status" = 404 ] || bad "$1 answered $status, not 404"
    cmp -s "$work/site/$3" "$work/body" || bad "$1 for '$2' is not $3"
    has 'content-type: text/html' || bad "$1 is not text/html"
    secured "$1"
}
lost /nothing ja 404.html
lost /nothing de de/404.html
lost /es/nothing fr es/404.html
lost /zz/nothing it it/404.html
lost /404.html en 404.html

# `/` follows the browser's language; /en/ is English whatever the browser says.
home() { # <Accept-Language> <where, or nothing when `/` is the English page>
    status=$(get / -H "Accept-Language: $1")
    has 'vary: accept-language' || bad "/ for '$1' does not say that it depends on the language"
    if [ -n "$2" ]; then
        if [ "$status" != 302 ] || ! has "location: $2"; then bad "/ for '$1' does not lead to $2 ($status)"; fi
    elif [ "$status" != 200 ] || ! cmp -s "$work/site/index.html" "$work/body"; then
        bad "/ for '$1' is not the English page ($status)"
    fi
}
for tongue in es gl fr de pt it; do home "$tongue" "/$tongue/"; done
home 'ca-ES,ca;q=0.9,es;q=0.8,en;q=0.7' /es/
home 'en-GB,en;q=0.9,fr;q=0.8' ''
home 'ja' ''
home '' ''
[ "$(get '/?a=b' -H 'Accept-Language: es')" = 302 ] && has 'location: /es/?a=b' || bad "/ loses its query"
[ "$(get /en/ -H 'Accept-Language: es')" = 200 ] || bad "/en/ is not served to a Spanish browser"
cmp -s "$work/site/index.html" "$work/body" || bad "/en/ is not the English page"
secured /en/
[ "$(get /en)" = 308 ] && has 'location: /en/' || bad "/en does not lead to /en/"

# The other English pages have no folder.
leads() { # <path> <where>
    status=$(get "$1")
    if [ "$status" != 307 ] || ! has "location: $2"; then bad "$1 does not lead to $2 ($status)"; fi
}
leads /en/download /download/
leads /en/privacy/ /privacy/
[ "$(get /en//example.com)" = 404 ] || bad "/en/ leads out of the site"

[ "$(get / -H 'Accept-Encoding: gzip')" = 200 ] || bad "/ is not served to who takes gzip"
has 'content-encoding: gzip' || bad "/ is not compressed"
python3 -I -c 'import gzip, sys; sys.exit(gzip.open(sys.argv[1]).read() != open(sys.argv[2], "rb").read())' \
    "$work/body" "$work/site/index.html" || bad "/ compressed is not its file"
[ "$(get /favicon.ico)" = 200 ] || bad "favicon.ico is not served"
has 'cache-control: max-age=86400' || bad "favicon.ico is not kept for a day"
[ "$(get /sitemap.xml)" = 200 ] || bad "sitemap.xml is not served"
has 'content-type: text/xml' || has 'content-type: application/xml' || bad "sitemap.xml is not XML"

[ "$(get /img/en/step-1.png)" = 200 ] || bad "a picture is not served"
has 'content-type: image/png' || bad "a picture is not image/png"
has 'cache-control: max-age=86400' || bad "a picture is not kept for a day"
[ "$(get /robots.txt)" = 200 ] || bad "robots.txt is not served"
has 'content-type: text/plain' || bad "robots.txt is not text/plain"
for file in assetlinks.json apple-app-site-association; do
    [ "$(get "/.well-known/$file")" = 200 ] || bad "$file is not served"
    has 'content-type: application/json' || bad "$file is not application/json"
done
[ "$(get /.well-known/security.txt)" = 200 ] || bad "security.txt is not served"
has 'content-type: text/plain' || bad "security.txt is not text/plain"

# What is in the directory and is not the website.
while IFS= read -r file; do
    path=/${file#"$work/site/"}
    case $path in */index.html | /index.html | /img/* | /.well-known/* | /favicon.ico | /sitemap.xml | /robots.txt) continue ;; esac
    for path in "$path" "/img/..$path" "/img/%2e%2e$path" "/i/..$path"; do
        status=$(get "$path")
        [ "$status" = 404 ] || bad "$path answered $status, not 404"
    done
done < <(find "$work/site" -type f)
for path in /src/ /text/ /img/ /img/en/ /zz/ /nothing /download/nothing /.well-known/ /v1/capabilities; do
    status=$(get "$path")
    [ "$status" = 404 ] || bad "$path answered $status, not 404"
done

# From any other address, only what a web server that was asked with https passes on.
to=$(python3 -I - <<'PY'
import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
try:
    s.connect(("192.0.2.1", 9))  # sends nothing: it says which address this computer would use
    print(s.getsockname()[0])
except OSError:
    pass
PY
)
if [ -n "$to" ]; then
    for path in / /i '/privacy/?a=b' /src/; do
        status=$(get "$path")
        if [ "$status" != 301 ] || ! has "location: https://homeflight.app$path"; then
            bad "$path in clear does not lead to https ($status)"
        fi
    done
    [ "$(get / -H 'X-Forwarded-Proto: https')" = 200 ] || bad "another web server is not served"
else
    echo "site-test: no other address here: the way to https is not checked"
fi

[ "$failed" = 0 ] || exit 1
echo "site-test: ok ($pages pages)"
