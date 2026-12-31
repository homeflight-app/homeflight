# The website

Static files served at `https://homeflight.app`: the home page, `/download/`, `/support/`, `/privacy/`, `/terms/`,
`/i` (the page an invitation link opens) and `/.well-known/` (the files that tie the domain to the apps). No script, no
cookie, no analytics and no external resource. English is at `/`, every other language at `/<lang>/`. Each language has
its `404.html`, and `sitemap.xml` lists the pages.

## The pages

`python3 -I site/build.py` writes them; run it after any change and commit what it writes. By hand, only:

- `text/<lang>.json`: the words. **A new language is this file**, with the same keys as `en.json`, its two letters in
  `ORDER` of `build.py`, in `check.py` and in `tongue` of `server/deploy/Caddyfile`, and its picture (below).
- `links.json`: shops, downloads, SHA-256, source code and contact. Its `REPLACE_` are filled in when the site is
  published (below). `price_eur` is the only place with an amount; `check.py` refuses any other, and refuses it outside
  the download page. With `windows_signed` at `true` its warning goes away; with `mac_signed`, `download.mac_signed` takes the
  place of the steps. The support page sends to the download page for both, so it is right in either state.
- `src/`: the template, the bodies, the drawings and the one style sheet, which goes inside every page; `parts.py` has
  the small pieces. The bird comes from `brand/bird-light.svg`; the four pictures of step 2, from `i18n/pictures`.
- `img/<lang>/step-1.png` to `step-3.png`: the real pictures of the three steps. They appear, in place of the drawing,
  once the three exist.
- `img/<lang>/share.png` and `img/invitation.png` (what a chat shows of a link), `img/touch-icon.png` and `favicon.ico`:
  drawn by `pictures.mjs`. Run it again after changing the headline or `flight.svg`.
- `privacy.*` and `terms.*` have `REPLACE_` in every language, and a `draft` line that the page shows. The published
  site has neither (below).
- **JPEG:** the item "Do photos and videos arrive as they are?" of `support.sections` says that iPhone photos reach Windows as JPEG.
  It is true once both phone apps do it; do not publish it before.
  A photo too big for the phone to convert at full size goes as the original. Videos go as they are: tried on a Windows 10
  with only Microsoft's parts, HEVC ones do not play and H.264 ones do. Windows 11 was not tried.
- `privacy.*` and `terms.*` in `gl`, `fr`, `de`, `pt` and `it` are translations of the Spanish draft: a change in `es.json`
  or `en.json` has to be made in them too. Each names its country's authority beside the Spanish one.
- The Mac's steps in `gl` give the Spanish names, as macOS has no Galician; in `pt` they do not quote the button's name,
  which was not seen on a Mac.

The web server (`server/deploy/Caddyfile`) serves `/`, `/download/`, `/support/`, `/privacy/`, `/terms/`, the same under
each `/<lang>/` of two letters, `/img/*`, `/favicon.ico`, `/robots.txt`, `/sitemap.xml`, `/i` and the files of
`/.well-known/`, and answers 404 to the rest, with the 404 page of the visitor's language.
`/` leads to the page of the browser's language (302), and stays English for whoever asks for English or says nothing;
`/en/` is the English home page for everybody, so the English pages link there, while its canonical address is `/`.
The other `/en/...` pages lead to the English ones. This directory also holds `src/`, `text/` and the scripts.
A page with another name needs its line there; then
`server/deploy/site-test.sh <caddy binary>` says whether all are served.

## Publishing it

The seller's name and address are not in git. They are in a private file, shaped like `values.example.json`:

```sh
python3 -I site/build.py --values <private file> --out <folder outside git>
python3 -I site/check.py --release <that folder>
server/deploy/site-test.sh <caddy binary> <that folder>
```

The folder holds only what is served. Dates (`2030-01-31`), periods and countries are written once and come out in
every language with the `release.` words of `text/<lang>.json`; a new country needs its name there. `safeguards`, on what
grounds Apple and Google handle data outside the EU, is written in each language. A shop with an empty link is not shown,
and while both are empty the home page shows no shops and the download page says they are coming soon. `seller_tax_id` may be
empty: then nothing is shown and `check.py` warns.
Other keys, such as `proposals`, are notes for whoever keeps the file. `HF_SITE_FILES` (`server/deploy/env.example`)
serves the folder.

## The invitation page and the domain's files

- `i/index.html` (English) and `i/<lang>.html`, written by `build.py` from `src/invitation.html`: no script at all, so
  the fragment (`#...`) is never read. Each has its language first and the others folded. The web server picks one by
  the browser's languages, always at the address `/i`; a host that cannot serves the English one. The links open in a
  new tab: whoever leaves the page loses what its address holds. The shops appear once `links.json` has them.
- `.well-known/assetlinks.json`: Google Play (app-signing key and upload key) for `app.homeflight`.
- `.well-known/apple-app-site-association`: App Store Team ID for `<TEAM ID>.app.homeflight`, paths
  `/i` and `/i/*`.
- `.well-known/security.txt`: where a security fault is reported. It expires: renew it each year.
- `_headers`: response headers for hosts that read a file of that name (Netlify and similar).

`server/deploy` can serve it (`HF_SITE` in its `.env`), in plain http, for a web server that holds the name's certificate. The files of `.well-known/` have placeholders (`REPLACE_`): the ids
are of whoever publishes the apps. A deployment keeps its own filled copy, in `server/deploy/local/well-known/`, which git ignores,
and says so in `HF_WELL_KNOWN`; `preflight.sh` stops while a placeholder is left.
If Google Play signs with a key of its own, `assetlinks.json` needs that print too.
`python3 -I site/check.py` checks the files; `python3 -I site/check.py --release` also fails while
any `REPLACE_` value is left, and with a folder after it checks a finished site.

## Headers for `/i`

The headers are in `_headers` and repeated here as a comment block; on a host that does not read
`_headers`, set the same headers in its configuration. The apple-app-site-association file has no
extension and must be served as `application/json`.

```
# site/_headers
/i
  Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'
  Referrer-Policy: no-referrer
  Cache-Control: no-store
  X-Content-Type-Options: nosniff

/i/*
  Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'
  Referrer-Policy: no-referrer
  Cache-Control: no-store
  X-Content-Type-Options: nosniff

/.well-known/apple-app-site-association
  Content-Type: application/json
```
