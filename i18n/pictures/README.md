# The 64 pairing pictures

`pictures.json` draws the engine's 64 emoji (`EMOJIS` in `crates/hf-proto`), in the same order, for all three apps.
Source: Noto Emoji (monochrome) 3.002 (`ofl/notoemoji` in google/fonts, SHA-256 `de6c1883…08d27551`), SIL OFL 1.1;
`OFL.txt` ships beside it. It was written by `tools/pictures/gen.mjs`; do not edit or reformat it.

Format: `{ box: 240, pictures: [{ index, emoji, codepoint, es, en, d }] }`. `d` holds only absolute `M x y`,
`L x y`, `Q cx cy x y` and `Z` commands, integers, y down, fill rule non-zero.

The `es` and `en` fields are for reference only: the names shown come from `picture.<index>` in the catalogues.
`python3 -I tools/pictures/check.py` checks the file.
