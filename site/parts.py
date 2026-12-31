"""The pieces of a page that build.py puts together: text to HTML, drawings, links to the shops, the head."""

import html
import json
import re
import struct
from pathlib import Path

ROOT = Path(__file__).resolve().parent
ORIGIN = "https://homeflight.app"
PAGES = {"home": "", "download": "download/", "support": "support/", "privacy": "privacy/", "terms": "terms/"}
ARTICLES = {"support", "privacy", "terms"}
# The bird's colours in brand/bird-light.svg, as classes of src/style.css: on the band it is of white paper.
BIRD_CLASSES = {"#1f47c8": "b1", "#4468d6": "b2", "#5a7ade": "b3", "#7f98e6": "b4"}
PHOTO = (
    '<rect class="sky-photo" width="72" height="72" rx="8"/><circle class="sun" cx="52" cy="20" r="8"/>'
    '<path class="hill-2" d="M0 52L22 28L46 56V72H8Q0 72 0 64Z"/>'
    '<path class="hill" d="M14 72L46 38L72 62V64Q72 72 64 72Z"/>'
)
# Icons of our own on a 24 grid, none of them anybody's mark.
ICONS = {
    "monitor": '<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M12 16v4m-4 0h8"/>',
    "laptop": '<rect x="4.5" y="5" width="15" height="10.5" rx="1.75"/><path d="M2.5 19h19"/>',
    "terminal": '<rect x="3" y="4.5" width="18" height="15" rx="2"/><path d="M7 9.5l3 2.5l-3 2.5m5.5 0H17"/>',
    "phone": '<rect x="7" y="2.75" width="10" height="18.5" rx="2.25"/><path d="M11 18.25h2"/>',
}
# Four of the 64 pictures that two devices compare (i18n/pictures): the fox, the sailboat, the mushroom and the key.
COMPARED = (5, 62, 37, 63)
EMAIL = re.compile(r"([\w.+-]+)@([\w-]+(?:\.[\w-]+)+)")


def source(name):
    return (ROOT / "src" / name).read_text(encoding="utf-8").strip()


def root_of(lang):
    return "/" if lang == "en" else f"/{lang}/"


def mail_links(escaped):
    """Makes each e-mail address of a text already escaped one to tap; a narrow line breaks it before the @."""
    return EMAIL.sub(lambda found: f'<a href="mailto:{found[0]}">{found[1]}<wbr>@{found[2]}</a>', escaped)


def home_of(lang):
    """Where a link to the home page leads: `/` follows the browser's language, so English asks for /en/."""
    return "/en/" if lang == "en" else root_of(lang)


def inline(text, root):
    """**bold**, [a link](privacy) to another page of the site and e-mail addresses; everything else is plain text."""
    text = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", mail_links(html.escape(text)))
    return re.sub(r"\[(.+?)\]\((\w+)\)", lambda link: f'<a href="{root}{PAGES[link[2]]}">{link[1]}</a>', text)


def paragraphs(texts, root="/"):
    return "\n    ".join(f"<p>{inline(text, root)}</p>" for text in texts)


def table(rows, root):
    head = "".join(f'<th scope="col">{inline(cell, root)}</th>' for cell in rows[0])
    body = "\n".join("<tr>" + "".join(f"<td>{inline(cell, root)}</td>" for cell in row) + "</tr>" for row in rows[1:])
    return f"<table>\n<thead><tr>{head}</tr></thead>\n<tbody>\n{body}\n</tbody>\n</table>"


def article_item(item, root, name):
    """One piece of a section: any of a title, paragraphs, a list and a table, in this order."""
    parts = [f'<h3 id="{name}">{html.escape(item["title"])}</h3>'] if "title" in item else []
    parts += [paragraphs(item["text"], root)] if "text" in item else []
    parts += ["<ul>" + "".join(f"<li>{inline(line, root)}</li>" for line in item["list"]) + "</ul>"] if "list" in item else []
    parts += [table(item["table"], root)] if "table" in item else []
    return "    " + "\n    ".join(parts)


def article_sections(page, text, links, root):
    if page not in ARTICLES:
        return ""
    parts = []
    for number, section in enumerate(text[f"{page}.sections"], 1):
        items = "\n".join(article_item(item, root, f"part-{number}-{n}") for n, item in enumerate(section["items"], 1))
        parts.append(
            f'<section class="wrap split" aria-labelledby="part-{number}">\n  <h2 id="part-{number}">'
            f'{html.escape(section["heading"])}</h2>\n  <div>\n{items}\n  </div>\n</section>'
        )
    if page != "support":
        return "\n\n".join(parts)
    contact = mail_links(html.escape(links["contact"]))
    parts.append(
        f'<section class="wrap split" aria-labelledby="contact">\n  <h2 id="contact">{html.escape(text["support.contact"])}</h2>'
        f'\n  <div>\n    <p>{contact}</p>\n    {paragraphs([text["support.contact_text"]])}'
        "\n  </div>\n</section>"
    )
    return "\n\n".join(parts)


def jump(page, text):
    """The way to each group of questions; the legal pages are read from the top."""
    if page != "support":
        return ""
    names = {f"part-{number}": section["heading"] for number, section in enumerate(text["support.sections"], 1)}
    names["contact"] = text["support.contact"]
    links = " ".join(f'<a href="#{name}">{html.escape(heading)}</a>' for name, heading in names.items())
    return f'<nav class="jump" aria-label="{html.escape(text["nav.on_page"])}">{links}</nav>'


def examples(items):
    return "\n".join(f'    <li><h3>{html.escape(item["title"])}</h3><p>{html.escape(item["text"])}</p></li>' for item in items)


def note(text):
    return f'<p class="note">{html.escape(text)}</p>' if text else ""


def unsigned(text, system):
    """What to do with the warning of a system about a program that is not signed yet."""
    steps = "".join(f"<li>{html.escape(step)}</li>" for step in text[f"download.{system}_steps"])
    intro = html.escape(text[f"download.{system}_unsigned"])
    return f'<div class="note">\n      <p>{intro}</p>\n      <ol>{steps}</ol>\n    </div>'


def bird_shape():
    svg = (ROOT.parent / "brand" / "bird-light.svg").read_text(encoding="utf-8")
    shape = "".join(re.findall(r"<polygon[^>]*/>", svg))
    for colour, name in BIRD_CLASSES.items():
        shape = shape.replace(f'fill="{colour}"', f'class="{name}"')
    return shape


def pictures():
    """The pictures that two devices compare: their shapes, once, and the four tiles that show them."""
    drawn = json.loads((ROOT.parent / "i18n" / "pictures" / "pictures.json").read_text(encoding="utf-8"))["pictures"]
    shapes = "".join(f'<path id="picture-{index}" d="{drawn[index]["d"]}"/>' for index in COMPARED)
    tiles = "".join(
        f'<g transform="translate({128 * (place % 2)} {128 * (place // 2)})"><rect class="tile" width="118" height="118" rx="20"/>'
        f'<use class="picture" href="#picture-{index}" transform="translate(23 23) scale(.3)"/></g>'
        for place, index in enumerate(COMPARED)
    )
    return {"pictures": shapes, "tiles": tiles}


def icon(name):
    return f'<svg class="icon" viewBox="0 0 24 24" aria-hidden="true" focusable="false">{ICONS[name]}</svg>'


def shot(lang, number, alt):
    """The real picture of a step, once site/img/<lang>/step-1.png to step-3.png exist: the three or none."""
    folder = ROOT / "img" / lang
    if not all((folder / f"step-{n}.png").is_file() for n in (1, 2, 3)):
        return ""
    path = folder / f"step-{number}.png"
    width, height = struct.unpack(">II", path.read_bytes()[16:24])
    return f'<img src="/img/{lang}/{path.name}" alt="{html.escape(alt)}" width="{width}" height="{height}" loading="lazy">'


def shops_open(links):
    return bool(links["app_store"] or links["play"])


def shops(links, lang, more=""):
    """The badges of Apple and Google with their links; a shop that is not open yet has an empty link and is left out."""
    badges = {"app_store": ("app-store.svg", "App Store"), "play": ("google-play.png", "Google Play")}
    found = []
    for key, (file, name) in badges.items():
        if links[key]:
            width, height = badge_size(ROOT / "img" / lang / file)
            image = f'<img src="/img/{lang}/{file}" alt="{name}" width="{round(48 * width / height)}" height="48">'
            found.append(f'<a href="{html.escape(links[key])}"{more}>{image}</a>')
    return " ".join(found)


def badge_size(path):
    if path.suffix == ".svg":
        return [float(size) for size in re.search(r'viewBox="0 0 ([\d.]+) ([\d.]+)"', path.read_text(encoding="utf-8")).groups()]
    return struct.unpack(">II", path.read_bytes()[16:24])


def home_shops(text, links, lang):
    if not shops_open(links):
        return ""
    return f'<p class="stores"><span>{html.escape(text["home.phones"])}</span> {shops(links, lang)}</p>'


def phones(text, links, lang):
    """The phone apps on the download page: price, oldest versions and shops, or that these do not have them yet."""
    about = [price(text, links, lang), text["download.phones_versions"]]
    if not shops_open(links):
        return paragraphs([text["phones.not_yet"], *about])
    return f'{paragraphs(about)}\n    <p class="stores">{shops(links, lang)}</p>'


def price(text, links, lang):
    """What the phone app costs: the only amount of the site, from links.json."""
    amount = f"€{links['price_eur']}" if lang == "en" else f"{links['price_eur']}\u00a0€"
    return text["download.phones_price" if shops_open(links) else "download.phones_price_later"].format(price=amount)


def head(page, lang, languages):
    """Description, addresses in other languages, and what a chat shows of a link to the page."""
    text = languages[lang]
    title = f"{text['home.headline_1']} {text['home.headline_2']}" if page == "home" else text[f"{page}.title"]
    description = html.escape(text[f"{page}.description"])
    own = f"{ORIGIN}{root_of(lang)}{PAGES[page]}"
    lines = [f'<meta name="description" content="{description}">', f'<link rel="canonical" href="{own}">']
    lines += [f'<link rel="alternate" hreflang="{other}" href="{ORIGIN}{root_of(other)}{PAGES[page]}">' for other in languages]
    lines += [f'<link rel="alternate" hreflang="x-default" href="{ORIGIN}/{PAGES[page]}">']
    lines += [f'<meta property="og:url" content="{own}">', *shared(title, description, f"{lang}/share.png")]
    return "\n".join(lines)


def shared(title, description, picture):
    return [
        '<meta property="og:type" content="website">',
        '<meta property="og:site_name" content="Homeflight">',
        f'<meta property="og:title" content="{html.escape(title)}">',
        f'<meta property="og:description" content="{description}">',
        f'<meta property="og:image" content="{ORIGIN}/img/{picture}">',
        '<meta property="og:image:width" content="1200">',
        '<meta property="og:image:height" content="630">',
        '<meta name="twitter:card" content="summary_large_image">',
    ]


def language_links(folder, current, languages):
    lines = []
    for lang, text in languages.items():
        here = ' aria-current="true"' if lang == current else ""
        name = html.escape(text["language"])
        to = f"{root_of(lang)}{folder}" if folder else home_of(lang)
        lines.append(f'        <li><a href="{to}" lang="{lang}" hreflang="{lang}"{here}>{name}</a></li>')
    return "\n".join(lines)


# A new tab: whoever leaves the invitation's page loses what its address holds after the #.
NEW_TAB = ' target="_blank" rel="noopener noreferrer"'


def invite_button(text, lang):
    return f'<p class="get"><a class="button" href="{root_of(lang)}download/"{NEW_TAB}>{html.escape(text["home.button"])}</a></p>'


def invite_shops(links, lang):
    """The badges under the button; on a phone they take its place."""
    found = shops(links, lang, NEW_TAB)
    return f'<p class="stores">{found}</p>' if found else ""


def invite_text(text, links, lang):
    """What to do on a computer and on a phone; the style puts the reader's own line first."""
    phone = text["invite.phone" if shops_open(links) else "invite.phone_later"]
    lines = [("computer", text["invite.computer"]), ("phone", phone), ("valid", text["invite.valid"])]
    said = "\n      ".join(f'<p class="{name}">{html.escape(line)}</p>' for name, line in lines)
    return f'<div class="lines">\n      {said}\n      </div>'


def other_tongues(current, languages, links):
    return "\n".join(
        f'    <details>\n      <summary lang="{lang}">{html.escape(text["language"])}</summary>\n      <section lang="{lang}">\n'
        f'        <h2>{html.escape(text["invite.title"])}</h2>\n        <p>{html.escape(text["invite.what"])}</p>\n'
        f"        {invite_button(text, lang)}\n      {invite_text(text, links, lang)}\n      </section>\n    </details>"
        for lang, text in languages.items()
        if lang != current
    )


def sitemap(languages):
    places = [f"{ORIGIN}{root_of(lang)}{folder}" for lang in languages for folder in PAGES.values()]
    lines = "\n".join(f"<url><loc>{place}</loc></url>" for place in places)
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n'
        f"{lines}\n</urlset>\n"
    )
