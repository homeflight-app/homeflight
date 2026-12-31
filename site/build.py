#!/usr/bin/env python3
"""Writes the website's pages from src/, text/<lang>.json and links.json.

English is at /, every other language at /<lang>/. A new language needs only its text/<lang>.json.
Without arguments the pages go beside this file, with their REPLACE_ placeholders, as git keeps them.
With `--values <file> --out <folder>` the finished site goes to a folder outside git; release.py fills it in.
"""

import argparse
import html
import json
import shutil
import string
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))
sys.dont_write_bytecode = True

import parts  # noqa: E402  (python -I leaves this directory out of the path)
import release  # noqa: E402
from parts import ARTICLES, PAGES, root_of, source  # noqa: E402

ORDER = ["en", "es", "gl", "fr", "de", "pt", "it"]
# What is served besides the pages.
SERVED = ("img", ".well-known", "_headers", "favicon.ico", "robots.txt")


class Template(string.Template):
    braceidpattern = r"[a-z][a-z0-9_]*(?:\.[a-z0-9_]+)*"


def read_languages():
    found = {path.stem: json.loads(path.read_text(encoding="utf-8")) for path in (ROOT / "text").glob("*.json")}
    return {lang: found[lang] for lang in ORDER if lang in found}


def words_of(lang, text, links):
    """What every page of a language may use: its texts, the links and the drawings."""
    bird = parts.bird_shape()
    values = {key: html.escape(value) for key, value in text.items() if isinstance(value, str)}
    for key, value in text.items():
        if isinstance(value, list) and isinstance(value[0], str):
            values[f"list.{key}"] = parts.paragraphs(value)
            values[f"items.{key}"] = "\n".join(f"    <li>{html.escape(item)}</li>" for item in value)
    values |= {f"link.{key}": html.escape(value) for key, value in links.items() if isinstance(value, str)}
    values |= {f"sum.{key}": html.escape(value) for key, value in links["sha256"].items()}
    values |= {f"icon.{name}": parts.icon(name) for name in parts.ICONS}
    values |= {
        "lang": lang,
        "code": lang.upper(),
        "root": root_of(lang),
        "home": parts.home_of(lang),
        "photo": parts.PHOTO,
        "bird": bird,
        "block.style": source("style.css"),
        "block.icons": source("icons.html"),
        "block.bird": f'<svg viewBox="146 338 384 397" aria-hidden="true" focusable="false">{bird}</svg>',
    }
    return values


def drawing(name, values):
    return Template(source(f"{name}.svg")).substitute(values)


def values_of(page, lang, languages, links):
    text, root = languages[lang], root_of(lang)
    values = words_of(lang, text, links)
    values |= {f"page.{key}": values.get(f"{page}.{key}", "") for key in ("title", "h1", "lead")}
    values |= {f"current.{name}": ' aria-current="page"' if name == page else "" for name in PAGES}
    shots = {f"shot.{number}": parts.shot(lang, number, text[f"home.step{number}_shot"]) for number in (1, 2, 3)}
    values |= shots
    if page in ARTICLES:
        values["page.lead"] = parts.mail_links(values["page.lead"])
    again = f'<p class="get"><a class="button" href="{root}download/">{values["home.button"]}</a></p>'
    if parts.shops_open(links):
        again += f'\n    <p class="stores">{parts.shops(links, lang)}</p>'
    values |= {
        "block.head": '<meta name="robots" content="noindex">' if page == "missing" else parts.head(page, lang, languages),
        "block.landed": "" if page == "missing" else drawing("landed", values),
        "block.again": again if page == "home" else "",
        "block.languages": parts.language_links(PAGES.get(page, ""), lang, languages),
    }
    if page == "home":
        drawn = drawing("pair", values | parts.pictures())
        values |= {
            "block.flight": drawing("flight", values),
            "block.detour": drawing("detour", values),
            "block.pair": "" if shots["shot.1"] else drawn,
            "class.shots": ' class="shots"' if shots["shot.1"] else "",
            "block.home_shops": parts.home_shops(text, links, lang),
            "block.examples": parts.examples(text["home.examples"]),
        }
    if page == "missing":
        values["block.lost"] = drawing("lost", values)
    return values | {
        "block.windows_unsigned": "" if links["windows_signed"] else parts.unsigned(text, "windows"),
        "block.mac_opening": parts.paragraphs([text["download.mac_signed"]]) if links["mac_signed"] else parts.unsigned(text, "mac"),
        "block.sections": parts.article_sections(page, text, links, root),
        "block.jump": parts.jump(page, text),
        "block.phones": parts.phones(text, links, lang),
        "block.draft": parts.note(text.get(f"{page}.draft", "")),
    }


def invitation(lang, languages, links):
    """The page of an invitation in one language, with the others folded below."""
    text = languages[lang]
    values = words_of(lang, text, links)
    about = parts.shared(text["invite.title"], values["invite.what"], "invitation.png")
    values |= {
        "block.head": "\n".join(['<meta name="robots" content="noindex">', *about]),
        "block.invite_button": parts.invite_button(text, lang),
        "block.invite_shops": parts.invite_shops(links, lang),
        "block.invite_text": parts.invite_text(text, links, lang),
        "block.other_tongues": parts.other_tongues(lang, languages, links),
    }
    return Template(source("invitation.html")).substitute(values) + "\n"


def pages(values=None):
    """Every file that is written: its path from site/ and its text; with `values`, as it is published."""
    languages = read_languages()
    links = json.loads((ROOT / "links.json").read_text(encoding="utf-8"))
    if values:
        languages = {lang: release.fill(text, release.texts(values, text, lang)) for lang, text in languages.items()}
        links |= values["links"]
    written = {"sitemap.xml": parts.sitemap(languages)}
    for lang in languages:
        for page in [*PAGES, "missing"]:
            words = values_of(page, lang, languages, links)
            body = source("article.html" if page in ARTICLES else f"{page}.html")
            words["block.body"] = Template(body).substitute(words)
            name = "404.html" if page == "missing" else f"{PAGES[page]}index.html"
            written[f"{root_of(lang)}{name}".lstrip("/")] = Template(source("template.html")).substitute(words) + "\n"
        written["i/index.html" if lang == "en" else f"i/{lang}.html"] = invitation(lang, languages, links)
    return written


def copy_served(values, out):
    """The files that are not pages, with the ids of the apps in those of .well-known."""
    ids = release.app_ids(values)
    for name in SERVED:
        top = ROOT / name
        for path in [top] if top.is_file() else sorted(path for path in top.rglob("*") if path.is_file()):
            target = out / path.relative_to(ROOT)
            target.parent.mkdir(parents=True, exist_ok=True)
            if name == ".well-known":
                target.write_text(release.fill(path.read_text(encoding="utf-8"), ids), encoding="utf-8", newline="\n")
            else:
                shutil.copyfile(path, target)


def write(written, folder):
    for name, text in written.items():
        path = folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")
    print(f"{len(written)} pages written")


def main():
    parser = argparse.ArgumentParser(description="Writes the website's pages.")
    parser.add_argument("--values", type=Path, help="private file with what git does not keep (values.example.json)")
    parser.add_argument("--out", type=Path, help="folder outside git for the finished site")
    args = parser.parse_args()
    if bool(args.values) != bool(args.out):
        parser.error("--values and --out go together")
    if not args.values:
        write(pages(), ROOT)
        return 0
    out = args.out.resolve()
    if any((folder / ".git").exists() for folder in (out, *out.parents)):
        parser.error("--out is inside a git repository: the seller's address would end in it")
    values = json.loads(args.values.read_text(encoding="utf-8"))
    try:
        written = pages(values)
        copy_served(values, out)
    except (KeyError, TypeError, ValueError) as exc:
        print(f"build.py: a value is missing or wrong: {exc!r}", file=sys.stderr)
        return 1
    write(written, out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
