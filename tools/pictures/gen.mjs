// Generates pictures.json: the 64 pairing pictures as path data, from Noto Emoji (monochrome), SIL OFL 1.1.
// Usage: node gen.mjs <NotoEmoji[wght].ttf> <out.json>   (needs opentype.js 1.3.4)
import { createRequire } from 'module';
import fs from 'fs';
const opentype = createRequire(import.meta.url)('opentype.js');
const EMOJIS = ["🐶","🐱","🐭","🐹","🐰","🦊","🐻","🐼","🐨","🐯","🦁","🐮","🐷","🐸","🐵","🐔","🐧","🐦","🦆","🦉","🐴","🦄","🐝","🐛","🦋","🐌","🐞","🐢","🐍","🐙","🦀","🐠","🐬","🐳","🌵","🌲","🌻","🍄","🌙","⭐","🔥","🌈","❄️","🍎","🍋","🍌","🍉","🍇","🍓","🥕","🌽","🥐","🧀","🍕","🎂","⚽","🎸","🎈","🚲","🚗","✈️","🚀","⛵","🔑"];
const ES = "perro gato ratón hámster conejo zorro oso panda koala tigre león vaca cerdo rana mono gallina pingüino pájaro pato búho caballo unicornio abeja oruga mariposa caracol mariquita tortuga serpiente pulpo cangrejo pez delfín ballena cactus pino girasol seta luna estrella fuego arcoíris copo manzana limón plátano sandía uvas fresa zanahoria maíz cruasán queso pizza tarta balón guitarra globo bicicleta coche avión cohete velero llave".split(' ');
const EN = "dog cat mouse hamster rabbit fox bear panda koala tiger lion cow pig frog monkey chicken penguin bird duck owl horse unicorn bee caterpillar butterfly snail ladybird turtle snake octopus crab fish dolphin whale cactus pine sunflower mushroom moon star fire rainbow snowflake apple lemon banana watermelon grapes strawberry carrot corn croissant cheese pizza cake ball guitar balloon bicycle car plane rocket sailboat key".split(' ');
const BOX = 240, PAD = 6;
const font = opentype.loadSync(process.argv[2]);
const out = EMOJIS.map((e, i) => {
  const cp = e.codePointAt(0);
  const g = font.charToGlyph(String.fromCodePoint(cp));
  if (!g || g.index === 0) throw new Error('no glyph for ' + e);
  const p = g.getPath(0, 0, font.unitsPerEm), b = p.getBoundingBox();
  const s = (BOX - 2 * PAD) / Math.max(b.x2 - b.x1, b.y2 - b.y1);
  const ox = (BOX - (b.x2 - b.x1) * s) / 2 - b.x1 * s, oy = (BOX - (b.y2 - b.y1) * s) / 2 - b.y1 * s;
  const X = (v) => Math.round(v * s + ox), Y = (v) => Math.round(v * s + oy);
  let d = [], last = null;
  for (const c of p.commands) {
    if (c.type === 'M') { d.push(`M ${X(c.x)} ${Y(c.y)}`); last = [X(c.x), Y(c.y)]; }
    else if (c.type === 'L') { const q = [X(c.x), Y(c.y)]; if (q[0] !== last[0] || q[1] !== last[1]) d.push(`L ${q[0]} ${q[1]}`); last = q; }
    else if (c.type === 'Q') { d.push(`Q ${X(c.x1)} ${Y(c.y1)} ${X(c.x)} ${Y(c.y)}`); last = [X(c.x), Y(c.y)]; }
    else if (c.type === 'C') { d.push(`C ${X(c.x1)} ${Y(c.y1)} ${X(c.x2)} ${Y(c.y2)} ${X(c.x)} ${Y(c.y)}`); last = [X(c.x), Y(c.y)]; }
    else if (c.type === 'Z') d.push('Z');
  }
  return { index: i, emoji: e, codepoint: 'U+' + cp.toString(16).toUpperCase(), es: ES[i], en: EN[i], d: d.join(' ') };
});
if (ES.length !== 64 || EN.length !== 64) throw new Error('names');
const doc = { source: 'Noto Emoji (monochrome), Version 3.002, google/fonts ofl/notoemoji/NotoEmoji[wght].ttf, default instance', licence: 'SIL Open Font License 1.1, Copyright 2013 Google LLC', box: BOX, fill: 'nonzero', commands: 'absolute M L Q C Z, integers, y down', pictures: out };
fs.writeFileSync(process.argv[3], JSON.stringify(doc).replace(/\{"index"/g, '\n{"index"') + '\n');
console.log(out.length, fs.statSync(process.argv[3]).size, new Set(out.flatMap(o => o.d.match(/[A-Z]/g))));
