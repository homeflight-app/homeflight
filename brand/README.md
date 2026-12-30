# The folded bird

Soft folds, no seams. The facets share their corners and edges; each lower one runs a
little under its upper neighbour, so that no background shows between them. Do not thicken pieces with strokes.

- `icon.svg`: the app icon, square; the system or the packager rounds it. From 32 px up.
- `icon-small.svg`: the same with a larger bird, for 24 px and less.
- `bird-light.svg`, `bird-dark.svg`: the bird inside the apps, on the light and the dark theme (24 to 102 px).
- `bird-silhouette.svg`: one colour: the resting place of the bird (`arc`), tray icons of one colour, themed icons.

`node tools/icons/make.mjs` writes the icons made from these (see `desktop/app/README.md`).
