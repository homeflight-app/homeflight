"""Checks the pairing pictures against the engine's emoji and the catalogues.

Usage: python3 -I tools/pictures/check.py [FILE]   (FILE defaults to i18n/pictures/pictures.json)

Exactly 64 entries in order, the same emoji as `EMOJIS` in hf-proto, a 240 box, paths made only of
absolute M, L, Q and Z commands with numbers from -2 to 242, and the names of `picture.<index>` in
en.json and es.json. Prints one line per problem and exits 1 if there is any.
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EMOJIS = re.compile(r"pub const EMOJIS: \[&str; 64\] = \[(.*?)\];", re.DOTALL)
COMMAND = r"(M -?\d+ -?\d+|L -?\d+ -?\d+|Q( -?\d+){4}|Z)"
PATH = re.compile(rf"{COMMAND}( {COMMAND})*")
NUMBER = re.compile(r"-?\d+")


def problems(data: dict) -> list:
    source = (ROOT / "crates/hf-proto/src/pairing/mod.rs").read_text(encoding="utf-8")
    emojis = re.findall(r'"([^"]+)"', EMOJIS.search(source).group(1))
    catalogues = {
        lang: json.loads((ROOT / f"i18n/{lang}.json").read_text(encoding="utf-8"))
        for lang in ("en", "es")
    }
    found = []
    pictures = data["pictures"]
    if data["box"] != 240:
        found.append(f"box is {data['box']}, not 240")
    if [picture["index"] for picture in pictures] != list(range(64)):
        found.append("the entries are not index 0 to 63 in order")
    for picture, emoji in zip(pictures, emojis):
        index, path = picture["index"], picture["d"]
        if picture["emoji"] != emoji:
            found.append(f"picture {index}: emoji {picture['emoji']} is {emoji} in the engine")
        if not PATH.fullmatch(path):
            found.append(f"picture {index}: d has something that is not an absolute M, L, Q or Z")
        elif not all(-2 <= int(number) <= 242 for number in NUMBER.findall(path)):
            found.append(f"picture {index}: d has a number outside -2 to 242")
        for lang, catalogue in catalogues.items():
            name = catalogue.get(f"picture.{index}")
            if name != picture[lang]:
                found.append(f"picture {index}: {lang} name {picture[lang]!r}, catalogue {name!r}")
    return found


if __name__ == "__main__":
    file = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "i18n/pictures/pictures.json"
    found = problems(json.loads(file.read_text(encoding="utf-8")))
    for message in found:
        print(f"{file.name}: {message}")
    sys.exit(1 if found else 0)
