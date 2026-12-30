"""Checks the translation catalogues: one flat JSON object per language in i18n/.

Usage: python3 -I tools/i18n/check.py [--missing LANG] [DIR]   (DIR defaults to i18n/)
With --missing it only prints the keys LANG lacks, with their English and Spanish texts.

Every file is valid JSON with string values; every language has exactly the keys of en.json; its
placeholders are the same as en.json's (a .one may also use those of its .other); a .one key has its .other; no text is empty; and no
language listed in FORBIDDEN uses its forbidden words (i18n/README.md). Prints one line per problem and
exits 1 if there is any.
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PLACEHOLDER = re.compile(r"\{([^{}]+)\}")
# The forbidden words of each language. picture.63 is the drawing of a door key, not that word;
# lostkey.title and lostkey.text say which key is gone and where it was; what
# holds the passwords of a computer is called after it in German and Portuguese.
# The relay is called by its name where its user chooses one: the relay.* keys and two of Settings.
ALLOWED = {"picture.63", "nokeyring.mac", "nokeyring.locked", "lostkey.title", "lostkey.text"}
ALLOWED |= {"settings.server_bytes", "settings.advanced_hint"}
FORBIDDEN_EN_ES = re.compile(r"\b(relay|relé|clave|emparejar|contacto)\b", re.IGNORECASE)
FORBIDDEN = {
    "en.json": FORBIDDEN_EN_ES,
    "es.json": FORBIDDEN_EN_ES,
    "gl.json": re.compile(r"\b(relay|relés?|claves?|chaves?|emparellar|contactos?)\b", re.IGNORECASE),
    "pt.json": re.compile(r"\b(relay|relés?|chaves?|emparelhar|contactos?)\b", re.IGNORECASE),
    "fr.json": re.compile(r"\b(relais|clés?|appair\w*|jumel\w*|contact\w*)\b", re.IGNORECASE),
    # German joins words, so these are looked for inside them too.
    "de.json": re.compile(r"(relay|schlüssel|koppel|koppl|kontakt)", re.IGNORECASE),
    "it.json": re.compile(r"\b(relay|chiav[ei]|abbin\w*|associ\w*|contatt\w*)\b", re.IGNORECASE),
}


def load(path: Path):
    """Returns the object of a catalogue, or None after printing why it is not one."""
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as err:
        print(f"{path.name}: not valid JSON ({err})")
        return None
    if not isinstance(data, dict):
        print(f"{path.name}: not a JSON object")
        return None
    for key, text in data.items():
        if not isinstance(text, str):
            print(f"{path.name}: {key}: value is not a string")
            return None
    return data


def placeholders(text: str) -> set:
    return set(PLACEHOLDER.findall(text))


def placeholders_fit(key: str, got: set, en: dict) -> bool:
    """English's placeholders; a .one may add those of its .other (French says {count} for 0)."""
    want = placeholders(en[key])
    extra = set()
    if key.endswith(".one"):
        extra = placeholders(en.get(key[: -len(".one")] + ".other", ""))
    return want <= got <= want | extra


def check_file(name: str, data: dict, en: dict) -> bool:
    problems = []
    for key in sorted(set(en) - set(data)):
        problems.append(f"missing key {key}")
    for key in sorted(set(data) - set(en)):
        problems.append(f"extra key {key}")
    for key, text in sorted(data.items()):
        if not text.strip():
            problems.append(f"{key}: empty text")
        if key.endswith(".one") and key[: -len(".one")] + ".other" not in data:
            problems.append(f"{key}: has no .other key")
        if key in en and not placeholders_fit(key, placeholders(text), en):
            got, want = sorted(placeholders(text)), sorted(placeholders(en[key]))
            problems.append(f"{key}: placeholders {got} differ from en.json's {want}")
        if name in FORBIDDEN and key not in ALLOWED and not key.startswith("relay."):
            for word in FORBIDDEN[name].findall(text):
                problems.append(f"{key}: forbidden word {word!r}")
    for message in problems:
        print(f"{name}: {message}")
    return not problems


def print_missing(directory: Path, lang: str) -> int:
    """Prints each key that `lang` lacks, with its English and Spanish texts."""
    loaded = {}
    for code in ("en", "es", lang):
        path = directory / f"{code}.json"
        data = load(path) if path.exists() or code != lang else {}
        if data is None:
            return 1
        loaded[code] = data
    for key, text in loaded["en"].items():
        if key not in loaded[lang]:
            spanish = loaded["es"].get(key, "")
            print(f"{key}\n  en: {text}\n  es: {spanish}")
    return 0


def check_dir(directory: Path) -> int:
    files = sorted(directory.glob("*.json"))
    if not any(path.name == "en.json" for path in files):
        print("en.json: missing")
        return 1
    ok = True
    loaded = {}
    for path in files:
        data = load(path)
        if data is None:
            ok = False
        else:
            loaded[path.name] = data
    en = loaded.get("en.json")
    if en is None:
        return 1
    for name, data in loaded.items():
        ok = check_file(name, data, en) and ok
    return 0 if ok else 1


def main(args: list) -> int:
    lang = None
    if args[:1] == ["--missing"] and len(args) > 1:
        lang, args = args[1], args[2:]
    directory = Path(args[0]) if args else ROOT / "i18n"
    return print_missing(directory, lang) if lang else check_dir(directory)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
