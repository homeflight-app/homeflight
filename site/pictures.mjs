// Draws the pictures of the website that are not in its pages: what a chat shows of a link to it (img/<lang>/share.png,
// 1200 x 630, and img/invitation.png, without words), the icon of a phone's home screen and favicon.ico.
// Usage, after `python3 -I site/build.py` and `npm --prefix desktop/app ci`: node site/pictures.mjs
// The words are drawn in Inter if this computer has it. PLAYWRIGHT=<folder of the package> and CHROME=<browser> change those.
import { createRequire } from 'module';
import fs from 'fs';

const here = new URL('./', import.meta.url);
const read = (path) => fs.readFileSync(new URL(path, here), 'utf8');
const { chromium } = createRequire(new URL('../desktop/app/package.json', here))(process.env.PLAYWRIGHT ?? '@playwright/test');
const browser = await chromium.launch({ executablePath: process.env.CHROME });
const page = await browser.newPage({ viewport: { width: 1200, height: 630 }, reducedMotion: 'reduce' });

async function picture(path, body, more) {
  await page.setContent(`<!DOCTYPE html><style>${read('src/style.css')}
    :root { font-family: Inter, system-ui, sans-serif; }
    body { width: 1200px; height: 630px; position: relative; overflow: hidden; }
    h1 { position: absolute; left: 76px; top: 76px; font-size: 104px !important; letter-spacing: -0.045em; line-height: 1.02; }
    h1 span { display: block; } ${more}</style><body class="band">${body}`);
  fs.mkdirSync(new URL('./', new URL(path, here)), { recursive: true });
  await page.screenshot({ path: new URL(path, here).pathname });
}

const drawing = (html, name) => html.match(new RegExp(`<svg class="${name}".*?</svg>`, 's'))[0];
for (const file of fs.readdirSync(new URL('text/', here))) {
  const lang = file.replace('.json', '');
  const home = read(lang === 'en' ? 'index.html' : `${lang}/index.html`);
  const headline = home.match(/<h1>.*?<\/h1>/s)[0];
  await picture(`img/${lang}/share.png`, headline + drawing(home, 'flight'),
    '.flight { position: absolute; right: 48px; bottom: 0; width: 548px; max-width: none; margin: 0; }');
}
await picture('img/invitation.png', drawing(read('index.html'), 'flight'),
  '.flight { position: absolute; left: 72px; top: 0; height: 630px; width: 820px; max-width: none; margin: 0; }');

async function icon(name, size) {
  const svg = read(`../brand/${name}.svg`).replace(/ width="\d+" height="\d+"/, ` width="${size}" height="${size}"`);
  await page.setViewportSize({ width: size, height: size });
  await page.setContent(`<!DOCTYPE html><style>body { margin: 0; } svg { display: block; }</style>${svg}`);
  return page.screenshot();
}
fs.writeFileSync(new URL('img/touch-icon.png', here), await icon('icon', 180));

// An .ico is a list of pictures: 6 bytes, 16 for each one, and then the PNGs.
const pngs = [[16, await icon('icon-small', 16)], [32, await icon('icon', 32)], [48, await icon('icon', 48)]];
const head = Buffer.alloc(6 + 16 * pngs.length);
head.writeUInt16LE(1, 2);
head.writeUInt16LE(pngs.length, 4);
let offset = head.length;
pngs.forEach(([size, png], n) => {
  const at = 6 + 16 * n;
  head.writeUInt8(size, at);
  head.writeUInt8(size, at + 1);
  head.writeUInt16LE(1, at + 4);
  head.writeUInt16LE(32, at + 6);
  head.writeUInt32LE(png.length, at + 8);
  head.writeUInt32LE(offset, at + 12);
  offset += png.length;
});
fs.writeFileSync(new URL('favicon.ico', here), Buffer.concat([head, ...pngs.map(([, png]) => png)]));
await browser.close();
