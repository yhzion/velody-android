// Paints the launcher layers and docs/design/icon.png from docs/design/icon.svg; with a directory, writes them there with a sheet of sizes.
//   NODE_PATH=<node_modules with playwright> CHROMIUM_PATH=<chrome> node tools/stage/icon.mjs [preview directory]
// The themed icon, drawable/ic_velody_mono.xml, holds the same outline and is changed by hand.
import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const { chromium } = createRequire(import.meta.url)('playwright');
const [out] = process.argv.slice(2);
const root = fileURLToPath(new URL('../../', import.meta.url));
const artwork = fs.readFileSync(path.join(root, 'docs/design/icon.svg'), 'utf8');
const res = out ?? path.join(root, 'app/src/main/res');
const densities = { mdpi: 108, hdpi: 162, xhdpi: 216, xxhdpi: 324, xxxhdpi: 432 };
const browser = await chromium.launch({ channel: 'chromium', executablePath: process.env.CHROMIUM_PATH });
try {
  const page = await browser.newPage();
  const images = await page.evaluate(async ({ artwork, densities, preview }) => {
    const files = {};
    const canvas = (size) => Object.assign(document.createElement('canvas'), { width: size, height: size });
    const xml = new DOMParser().parseFromString(artwork, 'image/svg+xml');
    const svg = xml.documentElement;
    const background = xml.getElementById('velody-background');
    const layers = [];
    for (const name of ['background', 'foreground']) {
      // The visible square is 72 dp. Extend the wash across all 108 dp without scaling the face.
      const tile = svg.cloneNode(true);
      tile.setAttribute('viewBox', '-25 -25 150 150');
      tile.setAttribute('width', '1728');
      tile.setAttribute('height', '1728');
      for (const group of tile.querySelectorAll(':scope > g')) {
        if ((group.id === background.id) !== (name === 'background')) group.remove();
      }
      if (name === 'background') {
        const rect = tile.querySelector('rect');
        rect.setAttribute('x', '-25'); rect.setAttribute('y', '-25');
        rect.setAttribute('width', '150'); rect.setAttribute('height', '150');
      }
      const image = new Image();
      image.src = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(new XMLSerializer().serializeToString(tile));
      await image.decode();
      layers.push(image);
      for (const [density, side] of Object.entries(densities)) {
        const layer = canvas(side);
        layer.getContext('2d').drawImage(image, 0, 0, side, side);
        files[`mipmap-${density}/ic_velody_${name}.webp`] = layer.toDataURL('image/webp', 1);
      }
    }
    const shown = (size, circle = false) => {
      const tile = canvas(size), ctx = tile.getContext('2d');
      if (circle) ctx.arc(size / 2, size / 2, size / 2, 0, Math.PI * 2);
      else ctx.roundRect(0, 0, size, size, size / 4);
      ctx.clip();
      for (const image of layers) ctx.drawImage(image, 288, 288, 1152, 1152, 0, 0, size, size);
      return tile;
    };
    files['icon.png'] = shown(512).toDataURL();
    if (preview) {
      const sheet = canvas(640), ctx = sheet.getContext('2d');
      for (const [y, color] of [[0, '#f2f3f6'], [320, '#12141b']]) {
        ctx.fillStyle = color;
        ctx.fillRect(0, y, 640, 320);
        for (const x of [0, 320]) {
          ctx.drawImage(shown(200, x > 0), x + 60, y + 20);
          for (const [i, size] of [72, 48, 36].entries()) ctx.drawImage(shown(size, x > 0), x + 48 + i * 90, y + 268 - size / 2);
        }
      }
      files['sheet.png'] = sheet.toDataURL();
    }
    return files;
  }, { artwork, densities, preview: Boolean(out) });
  for (const [name, url] of Object.entries(images)) {
    const folder = !out && name === 'icon.png' ? path.join(root, 'docs/design') : res;
    const file = path.join(folder, name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, Buffer.from(url.split(',')[1], 'base64'));
  }
} finally {
  await browser.close();
}
