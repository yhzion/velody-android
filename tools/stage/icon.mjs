// Velody for the launcher: painted large by her own shaders, so that the icon is she herself, and laid on her night.
//   node tools/stage/icon.mjs            writes the two layers of the adaptive icon into app/src/main/res and docs/design/icon.png
//   node tools/stage/icon.mjs <out dir>  writes them there, with a sheet of how launchers cut and shrink them
import { createRequire } from 'module';
import { createServer } from 'http';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
import { GPU } from './room.mjs';
const { chromium } = createRequire(import.meta.url)('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const [OUT] = process.argv.slice(2);
const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '../..');
const WEB = path.join(ROOT, 'backend/stage/web');
const SIDE = 1728;
const ICE = ['#9fe8ff', '#b8a6ff', '#ff9ec7'];
const DENSITIES = { mdpi: 1, hdpi: 1.5, xhdpi: 2, xxhdpi: 3, xxxhdpi: 4 };
/** Lengths are dp of the layer: 108 on a side, of which a launcher shows the 72 in the middle and always the circle of 66. */
const HER = { mix: { joy: 0.92 }, look: ['+headphones #ff4f93'], r: 22.4, y: 1.8 };
const PAGE = `<!doctype html><link rel=icon href=data:,><style>body{margin:0;overflow:hidden}#stage{position:fixed;inset:0}#velody{position:absolute;inset:0;width:100%;height:100%}</style>
<div id=stage><svg id=velody xmlns="http://www.w3.org/2000/svg"><defs></defs></svg></div>
<script type=module>
import { Velody } from './velody.js';
const root = document.getElementById('velody');
const sig = { t: 0, beat: -1, phase: 0, pulse: 0, down: 0, bar: 0, energy: 0, bass: 0, mid: 0, high: 0, onset: 0, section: 0, hit: 0, line: -1, lineP: 0, voice: 0, mic: 0 };
let t = 10;
const step = (n) => { for (let i = 0; i < n; i++) { t += 1 / 60; v.frame(t, 1 / 60, sig); } };
let v = new Velody(root, 'velody', {});
window.paint = async ({ mix, look = [], r, y = 0, tint, side }) => {
  v.dispose(); v = new Velody(root, 'velody', {});
  const one = innerWidth / 108;
  v.setPalette(tint, true); v.place(innerWidth / 2, innerHeight / 2 + y * one, r * one, true);
  v.blinkAt = 1e9; v.gaze = { yaw: 0, pitch: 0, until: 1e9 };
  step(10);
  for (const l of look) if (!v.wear(l, 99)) throw new Error('no such look: ' + l);
  const { tailor } = v.painter;
  for (let n = 0; look.length && n < 300 && (n < 4 || tailor.waiting.length || [...tailor.drawings.values()].some((d) => !d.ready)); n++) { step(1); await new Promise((ok) => setTimeout(ok, 5)); }
  v.feel(mix, { at: t + 0.75, hold: 9 });
  step(100);
  await null; await null;
  const p = v.painter, k = side / innerWidth, her = sheet(side);
  her.getContext('2d').drawImage(p.canvas, p.box.x * k, p.box.y * k, p.box.w * k, p.box.h * k);
  window.layers = { foreground: her, background: night(side) };
};
const sheet = (side) => Object.assign(document.createElement('canvas'), { width: side, height: side });
/** The room she glows in: deep blue to violet, light where she is, and the rings of a sound going out from her. */
function night(side) {
  const c = sheet(side), g = c.getContext('2d'), one = side / 108;
  g.scale(one, one);
  const fill = (paint) => { g.fillStyle = paint; g.fillRect(0, 0, 108, 108); };
  const ramp = (made, stops) => { for (const [at, colour] of stops) made.addColorStop(at, colour); return made; };
  fill(ramp(g.createLinearGradient(30, 12, 78, 98), [[0, '#2b3bb0'], [0.45, '#2a1d7a'], [1, '#5a1a72']]));
  fill(ramp(g.createRadialGradient(54, 52, 0, 54, 52, 44), [[0, 'rgba(150,140,255,.85)'], [0.55, 'rgba(120,96,246,.38)'], [1, 'rgba(90,60,220,0)']]));
  for (const [r, a] of [[31, 0.2], [37.5, 0.13], [44.5, 0.08]]) {
    g.beginPath(); g.arc(54, 54, r, 0, 7); g.lineWidth = 1.1; g.strokeStyle = 'rgba(214,208,255,' + a + ')'; g.stroke();
  }
  return c;
}
/** By halves, so that no line of her falls between the points. */
function small(from, side) {
  let c = from;
  while (c.width / 2 >= side) { const half = sheet(c.width / 2), g = half.getContext('2d'); g.imageSmoothingQuality = 'high'; g.drawImage(c, 0, 0, half.width, half.width); c = half; }
  if (c.width === side) return c;
  const last = sheet(side), g = last.getContext('2d'); g.imageSmoothingQuality = 'high'; g.drawImage(c, 0, 0, side, side);
  return last;
}
window.layer = (name, side) => small(layers[name], side).toDataURL('image/webp', 1); // 1: nothing is lost
/** As a launcher shows it: the middle, cut to a shape. */
window.shown = (kind, side) => {
  const c = sheet(1152), g = c.getContext('2d'), n = 1152;
  g.beginPath();
  if (kind === 'circle') g.arc(n / 2, n / 2, n / 2, 0, 7);
  else for (let i = 0; i <= 720; i++) { const a = i * Math.PI / 360, q = (v) => Math.sign(v) * Math.abs(v) ** 0.4; g.lineTo(n / 2 * (1 + q(Math.cos(a))), n / 2 * (1 + q(Math.sin(a)))); }
  g.clip();
  for (const name of ['background', 'foreground']) g.drawImage(layers[name], 288, 288, n, n, 0, 0, n, n);
  return small(c, side).toDataURL('image/png');
};
window.sheetOf = async () => {
  const c = Object.assign(document.createElement('canvas'), { width: 1500, height: 760 }), g = c.getContext('2d');
  const at = async (kind, side, x, y) => { const i = new Image(); i.src = shown(kind, side); await i.decode(); g.drawImage(i, x, y); };
  g.fillStyle = '#f2f3f6'; g.fillRect(0, 0, 750, 760); g.fillStyle = '#12141b'; g.fillRect(750, 0, 750, 760);
  for (const x of [0, 750]) { await at('squircle', 432, x + 24, 24); await at('circle', 216, x + 490, 24); let y = 270; for (const s of [144, 96, 72, 48, 36]) { await at('squircle', s, x + 490, y); await at('circle', s, x + 490 + 150, y); y += s + 12; } }
  return c.toDataURL('image/png');
};
</script>`;
const TYPES = { '.js': 'text/javascript', '.wasm': 'application/wasm' };
const server = createServer((q, a) => {
  const name = q.url.split('?')[0], file = path.join(WEB, path.normalize(name));
  if (name === '/') return a.setHeader('content-type', 'text/html').end(PAGE);
  if (!fs.existsSync(file)) return a.writeHead(404).end();
  a.setHeader('content-type', TYPES[path.extname(file)] ?? 'application/octet-stream').end(fs.readFileSync(file));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true, args: GPU });
const page = await browser.newPage({ viewport: { width: SIDE / 2, height: SIDE / 2 }, deviceScaleFactor: 2 });
page.on('pageerror', (e) => console.log(String(e.stack || e).slice(0, 600)));
await page.goto(`http://127.0.0.1:${server.address().port}/`);
await page.waitForFunction(() => window.paint);
await page.waitForTimeout(1500);
await page.evaluate((o) => paint(o), { tint: ICE, side: SIDE, ...HER });
const write = (file, url) => { fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, Buffer.from(url.split(',')[1], 'base64')); console.log(file, fs.statSync(file).size); };
const res = OUT ?? path.join(ROOT, 'app/src/main/res');
for (const name of ['foreground', 'background']) {
  for (const [density, k] of Object.entries(DENSITIES)) write(path.join(res, `mipmap-${density}/ic_velody_${name}.webp`), await page.evaluate(([n, s]) => layer(n, s), [name, 108 * k]));
}
write(OUT ? path.join(OUT, 'icon.png') : path.join(ROOT, 'docs/design/icon.png'), await page.evaluate(() => shown('squircle', 512)));
if (OUT) write(path.join(OUT, 'sheet.png'), await page.evaluate(() => sheetOf()));
await browser.close();
server.close();
