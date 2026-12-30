# Translation catalogues

One flat JSON object per language in this directory: `i18n/<lang>.json`, with `<lang>` an ISO 639-1
code (`en`, `es`, `gl`, `fr`, `de`, `pt` and `it`).

- Keys are lower case `area.name` (`common.ok`, `plan.now`); values are plain strings.
- Placeholders are written `{name}`; every language keeps the same placeholders as `en.json`.
- Plurals are two keys, `key.one` and `key.other` (all seven languages have exactly these two
  forms). No ICU library is used.
- No text is empty. Never translate "Homeflight".

## Words the interface never uses

`relay`, `key` (Spanish `clave`), `pair` (`emparejar`), `contact` (`contacto`), and `person` as a
section: the interface says "destination". `tools/i18n/check.py` fails on the forbidden
forms of each language (listed there), except in `picture.63`, the drawing of a door key, in `nokeyring.locked` and `nokeyring.mac`, where the system's own store is named, and in `lostkey.title` and `lostkey.text`, said when this device's key is gone, and in the `relay.*` keys and the two of Settings that lead to them.
`python3 -I tools/i18n/check.py --missing <lang>` prints the keys a language lacks.

## Who adds a key

The change that uses it, in the seven languages at once. Run `python3 -I tools/i18n/check.py`.

## Generated texts

- `python3 -I tools/i18n/gen.py android <res dir>` writes `values/strings.xml` for `en` and
  `values-<lang>/strings.xml` for every other `i18n/<lang>.json`, plus `i18n-params.json` there.
- `python3 -I tools/i18n/gen.py ios <out dir>` writes `Localizable.xcstrings` with every language,
  plus `i18n-params.json` there.
- `python3 -I tools/i18n/gen.py params <key>` prints a key's placeholders in the order of `en.json`.
- Placeholders are numbered in the order they appear in `en.json` for that key; `.one`/`.other`
  pairs become one Android `<plurals>` or an iOS plural variation. The outputs are generated at
  build time and never committed.
- A `.one`/`.other` pair shares one placeholder order for both forms: the placeholders of
  `.other` in `en.json`, then those only in `.one`; `i18n-params.json` and `params` list the pair
  under its base key. In iOS plural variations `{count}` becomes `%N$lld` and other placeholders
  `%N$@`.
- A language that lacks a key of `en.json` (or has a different placeholder set) makes the generator
  fail, naming the language and the key; it writes nothing.
