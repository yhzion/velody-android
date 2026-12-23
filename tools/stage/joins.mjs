// Whether two lines of a song are ever seen at once, and whether letters lie on her face: played on the real page, counted in every frame from
// what is really drawn. A judge calls both a fault; this says it without one.
//   node tools/stage/joins.mjs <recording.jsonl> [--web dir] [--size 821x1088@2.25] [--json]
import { createRequire } from 'module';
import { createServer } from 'http';
import fs from 'fs';
import os from 'os';
import path from 'path';
import { fileURLToPath } from 'url';
import { CPU, GPU, room } from './room.mjs';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const DATA = process.env.CUE_DATA || `${os.homedir()}/.local/share/velody/stage`;
const args = process.argv.slice(2);
const option = (name, or) => {
  const i = args.indexOf(`--${name}`);
  return i < 0 ? or : args.splice(i, 2)[1];
};
const WEB = option('web', path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web'));
const [, W, H, DPR] = /^(\d+)x(\d+)@([\d.]+)$/.exec(option('size', '821x1088@2.25')).map(Number);
const JSON_ONLY = args.includes('--json');
const rows = fs.readFileSync(args[0], 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.webp': 'image/webp', '.png': 'image/png', '.jpg': 'image/jpeg', '.svg': 'image/svg+xml', '.woff2': 'font/woff2', '.wasm': 'application/wasm', '.json': 'application/json' };
const server = createServer((q, r) => {
  const name = path.normalize(decodeURIComponent(q.url.split('?')[0]));
  const at = name === '/' ? `${WEB}/index.html` : name.startsWith('/fonts/') ? DATA + name : name.startsWith('/media/') ? DATA + name.slice(6) : WEB + name;
  if (!fs.existsSync(at)) return r.writeHead(404).end();
  r.setHeader('content-type', TYPES[path.extname(at)] ?? 'application/octet-stream');
  r.end(fs.readFileSync(at));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true, args: room() ? GPU : CPU });
const page = await browser.newPage({ viewport: { width: W, height: H }, deviceScaleFactor: DPR });
page.on('pageerror', (e) => console.log('PAGE ERROR', String(e.stack || e).slice(0, 400)));
await page.goto(`http://127.0.0.1:${server.address().port}/?app=1`);
await page.waitForFunction(() => window.__stage?.letters);
const music = rows.filter((m) => m.key === 'music').at(-1).value;
await page.evaluate((rows) => {
  const player = (window.player = { zero: performance.now(), now: () => (performance.now() - player.zero) / 1000 });
  const left = rows.filter((m) => m.type !== 'play');
  for (const m of left) if (m.key === 'music') m.value.id = 'song';
  const feed = () => {
    while (left.length && (left[0].dt ?? 0) <= player.now()) __stage.handle(left.shift());
  };
  const tell = () => velody.receive({ type: 'music', id: 'song', position: player.now() * 1000, playing: true });
  feed();
  tell();
  setInterval(tell, 250);
  setInterval(feed, 30);
  const { type } = __stage.letters;
  let who = null;
  const drawn = new Map(); // line -> [strength, letters on her face] of this frame
  for (const [name, of] of [['debris', (b) => b.of], ['wordAt', (l) => l.name], ['through', (l) => l.name]]) {
    const draw = type[name];
    type[name] = function (thing, ...rest) {
      who = of(thing);
      draw.call(this, thing, ...rest);
    };
  }
  const { put } = type;
  type.put = function (glyph, piece, P, em, color, seed) {
    const name = who;
    const n = drawn.get(name) ?? [0, 0];
    n[0] = Math.max(n[0], P.see);
    const her = __stage.velodies.get('velody').pos;
    if (P.see > 0.3 && Math.hypot(P.x - her.x, P.y - her.y) < her.r * 0.6) n[1]++;
    drawn.set(name, n);
    return put.call(this, glyph, piece, P, em, color, seed);
  };
  window.__joins = [];
  let last = performance.now();
  const look = (now) => {
    requestAnimationFrame(look);
    const t = __stage.sig.t, dt = Math.min(0.1, (now - last) / 1000);
    last = now;
    const lines = [...drawn].filter(([, [see]]) => see > 0.25).map(([name]) => name);
    const face = [...drawn].reduce((sum, [, [, n]]) => sum + n, 0);
    if (lines.length > 1 || face) window.__joins.push([t, dt, lines.length > 1 ? 1 : 0, face]);
    drawn.clear();
  };
  requestAnimationFrame(look);
}, rows);
await page.waitForFunction((t) => player.now() >= t, music.duration - 1, { polling: 200, timeout: 600000 });
const seen = await page.evaluate(() => window.__joins);
await browser.close();
server.close();
const joins = music.lyrics.slice(1).map((l) => ({ t: l.t, both: 0, face: 0 }));
for (const [t, dt, both, face] of seen) {
  const j = joins.reduce((a, b) => (Math.abs(b.t - t) < Math.abs(a.t - t) ? b : a), joins[0]);
  if (j && Math.abs(j.t - t) < 1.5) (j.both += both * dt), (j.face += face ? dt : 0);
}
const share = (f) => Math.round((100 * joins.filter(f).length) / Math.max(1, joins.length));
const out = { song: music.title, joins: joins.length, bothOver100ms: share((j) => j.both > 0.1), faceOver200ms: share((j) => j.face > 0.2), bothSeconds: +joins.reduce((s, j) => s + j.both, 0).toFixed(1), faceSeconds: +joins.reduce((s, j) => s + j.face, 0).toFixed(1) };
console.log(JSON.stringify(out));
if (!JSON_ONLY) for (const j of joins.filter((j) => j.both > 0.1 || j.face > 0.2).slice(0, 20)) console.log(`  ${j.t.toFixed(1)} s: both ${j.both.toFixed(2)} s, on her face ${j.face.toFixed(2)} s`);
