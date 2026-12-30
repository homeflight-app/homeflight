// The bird of brand/README.md, drawn from its files: one per theme, and its silhouette.
import dark from '../../../../../brand/bird-dark.svg?raw';
import light from '../../../../../brand/bird-light.svg?raw';
import silhouette from '../../../../../brand/bird-silhouette.svg?raw';

const inner = (svg: string) => svg.slice(svg.indexOf('>') + 1, svg.lastIndexOf('</svg>'));

export const LIGHT = inner(light);
export const DARK = inner(dark);
export const SILHOUETTE = inner(silhouette);

/** The box of the three files. */
export const VIEW_BOX = '146 338 384 397';
export const CENTRE = { x: 338, y: 536.5 };
