#!/usr/bin/env python3
"""Checks the static site: no script, no external resource, no price but the one of links.json, every language whole, the pages as
build.py writes them, no link that leads nowhere, valid well-known JSON.

With --release it also fails while a REPLACE_ placeholder is left in a served file
or the privacy page or the terms are still a draft. `--release <folder>` checks instead the finished
site that `build.py --values ... --out <folder>` wrote.
"""

import html
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))
sys.dont_write_bytecode = True

import build  # noqa: E402  (python -I leaves this directory out of the path)
import parts  # noqa: E402

LINK_PREFIXES = ("https://apps.apple.com/", "https://play.google.com/", "https://github.com/")
OWN_ORIGIN = "https://homeflight.app/"
PAGE_MAX = 100 * 1024
# A page whose `draft` line is not empty is not for publishing yet.
DRAFTS = ("privacy.draft", "terms.draft")
SELLER_PAGES = ("privacy/index.html", "terms/index.html")
MAY_BE_EMPTY = {*DRAFTS}
# The word of the texts is "dispositivo".
REFUSED_WORDS = {"es": re.compile(r"\baparatos?\b", re.I)}
WELL_KNOWN = ("assetlinks.json", "apple-app-site-association")

URL_RE = re.compile(r"https?://[^\s\"'<>]+")
ANCHOR_RE = re.compile(r"<a\b[^>]*>", re.I)
# Only a crawler or a chat that shows the link reads these addresses; the page itself loads nothing.
OWN_TAG_RE = re.compile(r'<link rel="(?:alternate|canonical)"[^>]*>|<meta property="og:(?:url|image)"[^>]*>', re.I)
PICTURE_RE = re.compile(r'<meta property="og:image" content="https://homeflight\.app/([^"]+)">')
LOCAL_RE = re.compile(r'\b(?:href|src)="(/[^"#]*)', re.I)
CSS_URL_RE = re.compile(r"url\((?!#)|@import", re.I)
HREF_RE = re.compile(r'\bhref\s*=\s*"([^"]*)"', re.I)
SCRIPT_RE = re.compile(r"<\s*script", re.I)
STYLE_RE = re.compile(r"<style\b.*?</style>", re.I | re.S)
TAG_RE = re.compile(r"<[^>]*>")
# A command to type says `$HOME`: not an amount.
CODE_RE = re.compile(r"<code>.*?</code>", re.S)
# What would run code or send the visitor, with the invitation after `#`, somewhere by itself.
ACTIVE_RE = re.compile(r"<[^>]*\son\w+\s*=|javascript:|<\s*(?:form|iframe|base)\b|http-equiv\s*=\s*\"?refresh", re.I)
SECTION_RE = re.compile(r'<section lang="(\w\w)">(.*?)</section>', re.S)
LANGUAGES = ["en", "es", "gl", "fr", "de", "pt", "it"]
INVITATION_PAGES = {"i/index.html": "en", **{f"i/{lang}.html": lang for lang in LANGUAGES if lang != "en"}}
# The amount is said by the stores and, once in each download page, by links.json.
AMOUNT_RE = re.compile(r"[€$£]|\b(?:EUR|USD|euros?|dollars?|dólares)\b|\d+[.,]\d{2}\b", re.I)
# The page of an invitation does not even say whether there is a price.
PRICE_RE = re.compile(
    r"[€$£]|\b(?:EUR|USD|free|(?<!works )once|gratis|gr[aá]tis|balde|gratuite?|gratuito|kostenlos|umsonst"
    r"|einmalig|una sola vez|unha soa vez|une seule fois|uma [uú]nica vez|una sola volta)\b"
    r"|\d+[.,]\d{2}\b",
    re.I,
)


def html_files(root=ROOT):
    return sorted(path for path in root.rglob("*.html") if path.relative_to(root).parts[0] != "src")


def allowed_url_spans(text):
    spans = []
    for anchor in ANCHOR_RE.finditer(text):
        href = HREF_RE.search(anchor.group(0))
        if href and href.group(1).startswith(LINK_PREFIXES):
            spans.append((anchor.start() + href.start(1), anchor.start() + href.end(1)))
    for tag in OWN_TAG_RE.finditer(text):
        if f'="{OWN_ORIGIN}' in tag.group(0):
            spans.append(tag.span())
    return spans


def bad_urls(text):
    spans = allowed_url_spans(text)
    bad = []
    for match in URL_RE.finditer(text):
        if not any(start <= match.start() < end for start, end in spans):
            bad.append(match.group(0))
    return bad


def visible_text(text):
    return TAG_RE.sub("", STYLE_RE.sub("", text))


def check_invitation(errors, rel, text):
    """The language of the file first and unfolded, then the others; nothing in it may lose what the address holds."""
    said = {lang: visible_text(body).strip() for lang, body in SECTION_RE.findall(text)}
    if list(said) != [INVITATION_PAGES[rel], *(lang for lang in LANGUAGES if lang != INVITATION_PAGES[rel])]:
        errors.append(f"{rel}: wants every language, its own first")
    errors += [f"{rel}: nothing in {lang}" for lang, words in said.items() if not words]
    if "REPLACE_" in visible_text(text):
        errors.append(f"{rel}: placeholder shown as text")
    if "canonical" in text or "og:url" in text or 'content="noindex"' not in text:
        errors.append(f"{rel}: wants noindex and no address of its own")
    errors += [f"{rel}: leaves the invitation: {anchor}" for anchor in ANCHOR_RE.findall(text) if parts.NEW_TAB not in anchor]


def prices_said(errors, rel, text):
    """The amounts of a page, but for the one that the download page says once."""
    if rel in INVITATION_PAGES:
        return PRICE_RE.findall(text)
    if rel.endswith("download/index.html"):
        lang = rel.split("/")[0] if rel.count("/") == 2 else "en"
        links = json.loads((ROOT / "links.json").read_text(encoding="utf-8"))
        shops = ("", links["app_store"])
        said = {parts.price(build.read_languages()[lang], links | {"app_store": shop, "play": shop}, lang) for shop in shops}
        if sum(text.count(price) for price in said) != 1:
            errors.append(f"{rel}: wants the price of links.json once")
        for price in said:
            text = text.replace(price, "", 1)
    return AMOUNT_RE.findall(text)


def check_html(errors, root=ROOT):
    for path in html_files(root):
        text = path.read_text(encoding="utf-8")
        rel = path.relative_to(root).as_posix()
        if SCRIPT_RE.search(text):
            errors.append(f"{rel}: contains a script")
        if ACTIVE_RE.search(text):
            errors.append(f"{rel}: runs code or leaves the page by itself")
        if len(text.encode()) > PAGE_MAX:
            errors.append(f"{rel}: over 100 KiB")
        if text.count("<h1") != 1:
            errors.append(f"{rel}: wants one h1")
        if CSS_URL_RE.search(text):
            errors.append(f"{rel}: its style asks for a file")
        if rel in INVITATION_PAGES:
            check_invitation(errors, rel, text)
        errors += [f"{rel}: says a price: {price}" for price in prices_said(errors, rel, html.unescape(visible_text(CODE_RE.sub("", text))))]
        errors += [f"{rel}: external reference {url}" for url in bad_urls(text)]


def shape(value):
    """What a text is made of, without its words: two languages must have the same."""
    if isinstance(value, dict):
        return {key: shape(item) for key, item in value.items()}
    if isinstance(value, list):
        return [shape(item) for item in value]
    return str(type(value))


def empty_texts(value, key=""):
    if isinstance(value, (dict, list)):
        items = value.items() if isinstance(value, dict) else enumerate(value)
        return [found for name, item in items for found in empty_texts(item, f"{key}.{name}".lstrip("."))]
    return [key] if not str(value).strip() and key not in MAY_BE_EMPTY else []


def check_texts(errors):
    texts = build.read_languages()
    model = texts["en"]
    for lang, text in texts.items():
        for key in sorted(model.keys() ^ text.keys()):
            errors.append(f"text/{lang}.json: {'missing' if key in model else 'not in English'}: {key}")
        for key in sorted(model.keys() & text.keys()):
            if shape(model[key]) != shape(text[key]):
                errors.append(f"text/{lang}.json: not made like the English: {key}")
        for key in empty_texts(text):
            errors.append(f"text/{lang}.json: empty: {key}")
        if lang in REFUSED_WORDS and (word := REFUSED_WORDS[lang].search(json.dumps(text, ensure_ascii=False))):
            errors.append(f"text/{lang}.json: refused word: {word.group()}")
    for path in (ROOT / "text").glob("*.json"):
        if path.stem not in texts:
            errors.append(f"text/{path.name}: not a language of the site")


def check_built(errors):
    try:
        written = build.pages()
    except (KeyError, TypeError, ValueError) as exc:
        errors.append(f"build.py cannot write the pages: {exc!r}")
        return
    for name, text in written.items():
        path = ROOT / name
        if not path.is_file() or path.read_text(encoding="utf-8") != text:
            errors.append(f"{name}: not what build.py writes; run it")


def check_example(errors):
    """The example of the private values fills every placeholder of the pages, in every language."""
    values = json.loads((ROOT / "values.example.json").read_text(encoding="utf-8"))
    try:
        written = build.pages(values)
    except (KeyError, TypeError, ValueError) as exc:
        errors.append(f"values.example.json: build.py cannot write the pages: {exc!r}")
        return
    for name, text in written.items():
        check_finished(errors, name, text)


def check_finished(errors, name, text):
    """A page ready to publish: nothing left to fill in, no draft line, no link without a place to go."""
    if "REPLACE_" in text:
        errors.append(f"{name}: placeholder left for release")
    if 'href=""' in text:
        errors.append(f"{name}: a link leads nowhere")
    drafts = {words[key] for words in build.read_languages().values() for key in DRAFTS} - {""}
    if any(draft in html.unescape(text) for draft in drafts):
        errors.append(f"{name}: still a draft")


def check_links(errors, root=ROOT):
    for path in html_files(root):
        text = path.read_text(encoding="utf-8")
        for link in sorted({*LOCAL_RE.findall(text), *PICTURE_RE.findall(text)}):
            # /en/ is the server's name for the English home page, which has no folder.
            name = ("" if link == "/en/" else link.lstrip("/")) + ("index.html" if link.endswith("/") else "")
            if not (root / name).is_file():
                errors.append(f"{path.relative_to(root)}: leads nowhere: {link}")


def check_well_known(errors, root=ROOT):
    for name in WELL_KNOWN:
        path = root / ".well-known" / name
        if not path.is_file():
            errors.append(f".well-known/{name}: missing")
            continue
        try:
            json.loads(path.read_text(encoding="utf-8"))
        except json.JSONDecodeError as exc:
            errors.append(f".well-known/{name}: invalid JSON: {exc}")


def served_files():
    files = html_files() + [ROOT / "_headers"]
    files += sorted((ROOT / ".well-known").glob("*"))
    return [path for path in files if path.is_file()]


def check_release(errors):
    for lang, text in build.read_languages().items():
        errors += [f"text/{lang}.json: still a draft: {key}" for key in DRAFTS if text[key]]
    for path in served_files():
        if "REPLACE_" in path.read_text(encoding="utf-8"):
            errors.append(f"{path.relative_to(ROOT)}: placeholder left for release")


def check_folder(errors, root):
    """The finished site: every page and served file, nothing else, and nothing left to fill in."""
    served = [path for name in build.SERVED for path in [ROOT / name, *(ROOT / name).rglob("*")] if path.is_file()]
    wanted = {*build.pages(), *(path.relative_to(ROOT).as_posix() for path in served)}
    found = {path.relative_to(root).as_posix(): path for path in root.rglob("*") if path.is_file()}
    errors += [f"{name}: missing" for name in sorted(wanted - found.keys())]
    errors += [f"{name}: not a file of the website" for name in sorted(found.keys() - wanted)]
    for name in sorted(wanted & found.keys()):
        if not name.startswith("img/") and name != "favicon.ico":
            check_finished(errors, name, found[name].read_text(encoding="utf-8"))
    # Spanish law (LSSI, art. 10) asks for it; the owner gives it, so this only warns.
    if any(f"{build.release.TAX_LABEL} " not in found[name].read_text(encoding="utf-8") for name in SELLER_PAGES if name in found):
        print("warning: the seller's tax number is not shown (seller_tax_id)", file=sys.stderr)
    check_html(errors, root)
    check_links(errors, root)
    check_well_known(errors, root)


def main():
    args = sys.argv[1:]
    if args[:1] not in ([], ["--release"]) or len(args) > 2:
        print("usage: check.py [--release [folder]]", file=sys.stderr)
        return 2
    errors = []
    if len(args) == 2:
        check_folder(errors, Path(args[1]).resolve())
    else:
        check_html(errors)
        check_texts(errors)
        check_built(errors)
        check_example(errors)
        check_links(errors)
        check_well_known(errors)
        if args:
            check_release(errors)
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print("site ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
