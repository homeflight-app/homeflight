// Writes every icon made from the bird in brand/: the app icons, the tray icons and the ones of the
// web page. Usage, from the repository root, after `npm --prefix desktop/app ci`: node tools/icons/make.mjs
// The SVGs are drawn by the Chromium of Playwright, already a development dependency of the app.
import { createRequire } from 'module';
import fs from 'fs';

const root = new URL('../../', import.meta.url);
const at = (p) => new URL(p, root);
const { chromium } = createRequire(at('desktop/app/package.json'))('@playwright/test');

const read = (name) => fs.readFileSync(at('brand/' + name), 'utf8').trim();
const out = 'desktop/app/src-tauri/icons/';
// The corner of the Linux and Windows icons and of the web page, in the SVG's 200 units.
const rounded = (svg) => {
  if (!svg.includes('rx="0"')) throw new Error('no square background to round');
  return svg.replace('rx="0"', 'rx="46"');
};
const big = rounded(read('icon.svg'));
const small = rounded(read('icon-small.svg'));
const appIcon = (size) => (size <= 24 ? small : big);
const silhouette = read('bird-silhouette.svg');

const browser = await chromium.launch();
const page = await browser.newPage();

// `svg` in a transparent square of `size` pixels, `inner` pixels wide and high, in the middle of it.
async function draw(svg, size, inner = size) {
  const sized = svg.replace(/^<svg([^>]*?)( width="\d+" height="\d+")?>/, `<svg$1 width="${inner}" height="${inner}">`);
  const { png, rgba } = await page.evaluate(
    async ({ url, size, inner }) => {
      const image = new Image();
      image.src = url;
      await image.decode();
      const canvas = Object.assign(document.createElement('canvas'), { width: size, height: size });
      const context = canvas.getContext('2d');
      context.drawImage(image, (size - inner) / 2, (size - inner) / 2, inner, inner);
      return { png: canvas.toDataURL('image/png'), rgba: [...context.getImageData(0, 0, size, size).data] };
    },
    { url: 'data:image/svg+xml;base64,' + Buffer.from(sized).toString('base64'), size, inner },
  );
  return { png: Buffer.from(png.split(',')[1], 'base64'), rgba };
}
const png = async (svg, size, inner) => (await draw(svg, size, inner)).png;
const write = (path, data) => fs.writeFileSync(at(path), data);

// PNGs of the Linux package.
const files = { '32x32': 32, '64x64': 64, '128x128': 128, '128x128@2x': 256, icon: 512, StoreLogo: 50 };
for (const s of [30, 44, 71, 89, 107, 142, 150, 284, 310]) files[`Square${s}x${s}Logo`] = s;
for (const [name, size] of Object.entries(files)) write(`${out}${name}.png`, await png(appIcon(size), size));

// The Windows Store package: each logo at every scale, and the icon of the taskbar and the lists at each size.
fs.mkdirSync(at(out + 'store'), { recursive: true });
for (const [name, side] of Object.entries({ Square150x150Logo: 150, Square44x44Logo: 44, StoreLogo: 50 })) {
  for (const scale of [100, 125, 150, 200, 400]) {
    // Microsoft's certification takes no logo over 200 KB.
    if (side * scale > 40000) continue;
    const size = Math.round((side * scale) / 100);
    write(`${out}store/${name}.scale-${scale}.png`, await png(appIcon(size), size));
  }
}
for (const size of [16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256]) {
  write(`${out}store/Square44x44Logo.targetsize-${size}.png`, await png(appIcon(size), size));
}

// The .ico. Tauri takes its first image as the window's icon, so 32 goes first.
const images = [];
for (const size of [32, 16, 20, 24, 40, 48, 64, 256]) images.push({ size, data: await png(appIcon(size), size) });
const head = Buffer.alloc(6 + 16 * images.length);
head.writeUInt16LE(1, 2);
head.writeUInt16LE(images.length, 4);
let offset = head.length;
images.forEach(({ size, data }, i) => {
  const entry = 6 + 16 * i;
  head[entry] = head[entry + 1] = size % 256;
  head.writeUInt16LE(1, entry + 4);
  head.writeUInt16LE(32, entry + 6);
  head.writeUInt32LE(data.length, entry + 8);
  head.writeUInt32LE(offset, entry + 12);
  offset += data.length;
});
write(out + 'icon.ico', Buffer.concat([head, ...images.map((image) => image.data)]));

// The .icns, on Apple's grid: the rounded square takes 824 of 1024, with a clear margin around it.
const mac = (size) => draw(appIcon(size), size, (size * 824) / 1024);
const chunk = (type, data) => {
  const header = Buffer.alloc(8);
  header.write(type, 'ascii');
  header.writeUInt32BE(data.length + 8, 4);
  return Buffer.concat([header, data]);
};
// The old 16 and 32 px entries: each colour channel as runs of literal bytes, and the alpha apart.
const channel = (rgba, c) => {
  const values = rgba.filter((_, i) => i % 4 === c);
  const runs = [];
  for (let i = 0; i < values.length; i += 128) {
    const run = values.slice(i, i + 128);
    runs.push(run.length - 1, ...run);
  }
  return runs;
};
const chunks = [];
for (const [type, mask, size] of [['is32', 's8mk', 16], ['il32', 'l8mk', 32]]) {
  const { rgba } = await mac(size);
  chunks.push(chunk(type, Buffer.from([0, 1, 2].flatMap((c) => channel(rgba, c)))));
  chunks.push(chunk(mask, Buffer.from(rgba.filter((_, i) => i % 4 === 3))));
}
for (const [type, size] of Object.entries({ ic07: 128, ic08: 256, ic09: 512, ic10: 1024, ic11: 32, ic12: 64, ic13: 256, ic14: 512 })) {
  chunks.push(chunk(type, (await mac(size)).png));
}
write(out + 'icon.icns', chunk('icns', Buffer.concat(chunks)));

// The tray: the silhouette in one colour, from edge to edge of its square. macOS takes a template
// image of 36 px with the bird 32 px high.
const tight = silhouette.replace(/viewBox="[^"]*"/, 'viewBox="157.1 349.4 361.9 374.1"');
const ink = (colour) => tight.replaceAll('currentColor', colour);
for (const size of [16, 20, 24, 32]) {
  write(`${out}tray/white-${size}.png`, await png(ink('#ffffff'), size));
  write(`${out}tray/black-${size}.png`, await png(ink('#1a1a1a'), size));
}
write(out + 'tray/template-36.png', await png(ink('#000000'), 36, 32));

// The web page keeps everything inline: its icon in the tab and the bird above the text.
const data = (type, bytes) => `data:${type};base64,${Buffer.from(bytes).toString('base64')}`;
const links = [
  `<link rel="icon" type="image/png" sizes="32x32" href="${data('image/png', await png(big, 32))}">`,
  `<link rel="icon" type="image/svg+xml" href="${data('image/svg+xml', small)}">`,
].join('\n');
const inline = big.replace(/^<svg[^>]*>/, '<svg viewBox="0 0 200 200" aria-hidden="true" focusable="false">');
const between = (text, name, content) => {
  const marks = new RegExp(`(<!-- ${name} -->\\n)[\\s\\S]*?(\\n *<!-- /${name} -->)`);
  if (!marks.test(text)) throw new Error('no marks for ' + name);
  return text.replace(marks, (_, open, close) => open + content + close);
};
const html = fs.readFileSync(at('site/i/index.html'), 'utf8');
write('site/i/index.html', between(between(html, 'icons', links), 'bird', '  ' + inline));

await browser.close();
