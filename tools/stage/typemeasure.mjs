// How well the words of a song can be read on the real page while they are sung: is every one in its place, upright, whole, uncovered
// and in contrast from just before it is sung until it has been sung, by the page's own geometry; how far the blow of each word is from
// its moment; and, with --shots, frames for reading them by machine (typeread.py).
//   node tools/stage/typemeasure.mjs <recording.jsonl> [--from s] [--to s] [--size 821x1088@2.25] [--slow n] [--shots dir]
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
const WEB = path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web');
const args = process.argv.slice(2);
const option = (name, or) => {
  const i = args.indexOf(`--${name}`);
  return i < 0 ? or : args.splice(i, 2)[1];
};
const [, W, H, DPR] = /^(\d+)x(\d+)@([\d.]+)$/.exec(option('size', '821x1088@2.25')).map(Number);
const [FROM, TO, SLOW, SHOTS] = [Number(option('from', 0)), Number(option('to', 60)), Number(option('slow', 0)), option('shots', '')];
const rows = fs.readFileSync(args[0], 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.webp': 'image/webp', '.png': 'image/png', '.jpg': 'image/jpeg', '.svg': 'image/svg+xml', '.woff2': 'font/woff2', '.wasm': 'application/wasm' };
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
if (SLOW) await (await page.context().newCDPSession(page)).send('Emulation.setCPUThrottlingRate', { rate: SLOW });
await page.evaluate(([rows, from]) => {
  const player = (window.player = { zero: performance.now() - from * 1000, now: () => (performance.now() - player.zero) / 1000 });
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
  // Watched from inside, in every frame of the page.
  window.__seen = {};
  const P = {};
  /** Where a word really is in this frame, as far as it has been sung. */
  const boxOf = (l, w, t) => {
    const b = { x0: Infinity, x1: -Infinity, y0: Infinity, y1: -Infinity };
    for (const c of w.letters) if (t >= c.T) {
      __stage.letters.type.pose(l, w, c, null, t, P);
      if (P.one > 0.5) continue;
      const [hw, hh] = [((c.glyph.x1 - c.glyph.x0) / 2000) * c.em * P.sx, ((c.glyph.y1 - c.glyph.y0) / 2000) * c.em * P.sy];
      b.x0 = Math.min(b.x0, P.x - hw); b.x1 = Math.max(b.x1, P.x + hw); b.y0 = Math.min(b.y0, P.y - hh); b.y1 = Math.max(b.y1, P.y + hh);
    }
    return b.x1 > b.x0 ? b : null;
  };
  const covers = (a, b) => {
    if (!b) return false;
    const [x, y] = [Math.min(a.x1, b.x1) - Math.max(a.x0, b.x0), Math.min(a.y1, b.y1) - Math.max(a.y0, b.y0)];
    return x > 0 && y > 0 && x * y > 0.12 * (a.x1 - a.x0) * (a.y1 - a.y0);
  };
  const look = () => {
    requestAnimationFrame(look);
    const { letters, sig, velodies } = __stage;
    if (!letters) return;
    const { type } = letters;
    const t = sig.t;
    const her = velodies.get('velody').pos;
    for (const l of type.order ?? []) for (const w of l.words) {
      if (t < w.t - 0.02 || t > w.end) continue;
      const s = (window.__seen[`${l.name} ${w.k}`] ??= { line: l.name, text: w.text, t: w.t, frames: 0, there: 0, upright: 0, near: 0, whole: 0, free: 0, large: 0, apart: 0, drawn: 0, clear: 0, hit: null });
      s.frames++;
      let [there, upright, near, whole, large, drawn] = [true, true, true, true, true, true];
      const mine = boxOf(l, w, t);
      const apart = !mine || !type.order.some((m) => m.words.some((o) => o !== w && t >= o.T && t < o.release && covers(mine, boxOf(m, o, t))));
      for (const c of w.letters) {
        if (t < c.t) continue; // its own syllable has not been sung yet
        type.pose(l, w, c, null, t, P);
        there &&= P.see > 0.9 && P.wipe > 0.9;
        drawn &&= c.glyph.slot >= 0;
        upright &&= Math.abs(P.a - (w.turn ?? 0) - (l.path ? c.turn : 0)) < 0.35 && Math.cos(P.yaw) * Math.cos(P.pitch) > 0.75;
        near &&= P.one > 0.5 || Math.hypot(P.x - c.x, P.y - c.y) < c.em * (0.35 + Math.abs(P.sy - 1) * 0.5 + Math.abs(P.sx - 1));
        const [hw, hh] = [(c.glyph.x1 - c.glyph.x0) / 2000, (c.glyph.y1 - c.glyph.y0) / 2000].map((v, i) => v * c.em * (i ? P.sy : P.sx));
        whole &&= P.x - hw > -2 && P.x + hw < type.w + 2 && P.y - hh > -2 && P.y + hh < type.h + 2;
        large &&= c.em * Math.min(P.sx, P.sy) >= 24;
      }
      const b = w.box;
      const [x, y] = [Math.max(b.x0, Math.min(her.x, b.x1)), Math.max(b.y0, Math.min(her.y, b.y1))];
      const lum = (c) => c[0] ** 2.2 * 0.2126 + c[1] ** 2.2 * 0.7152 + c[2] ** 2.2 * 0.0722;
      const [ink, ground] = [lum(type.colorOf(l, w)), lum(type.look.ground)];
      s.there += there; s.upright += upright; s.near += near; s.whole += whole; s.large += large; s.drawn += drawn; s.apart += apart;
      s.free += Math.hypot(x - her.x, y - her.y) > her.r * 0.75;
      s.clear += (Math.max(ink, ground) + 0.05) / (Math.min(ink, ground) + 0.05) > 3;
      if (s.hit == null) {
        type.pose(l, w, w.letters[0], null, t, P);
        if (t >= w.letters[0].t && P.heat > 0.3) s.hit = t - w.letters[0].t;
      }
    }
  };
  requestAnimationFrame(look);
}, [rows, FROM - 1.5]);
if (SHOTS) {
  fs.mkdirSync(SHOTS, { recursive: true });
  const music = rows.filter((m) => m.key === 'music').at(-1).value;
  const wanted = [];
  for (const [n, l] of music.lyrics.entries()) if (l.t > FROM && l.t < TO) {
    const at = Math.min((l.chars?.at(-1) ?? l.end - 0.3) + 0.12, l.end);
    await page.waitForFunction((at) => player.now() >= at, at, { polling: 'raf', timeout: 120000 });
    await page.screenshot({ path: path.join(SHOTS, `${n}.jpg`), type: 'jpeg', quality: 88, scale: 'css' });
    wanted.push({ n, text: l.text });
  }
  fs.writeFileSync(path.join(SHOTS, 'lines.json'), JSON.stringify(wanted));
}
await page.waitForFunction((t) => player.now() >= t, TO, { polling: 100, timeout: 300000 });
const seen = Object.values(await page.evaluate(() => window.__seen)).filter((s) => s.frames > 2);
await browser.close();
server.close();
const kinds = ['drawn', 'there', 'upright', 'near', 'whole', 'free', 'apart', 'large', 'clear'];
const good = seen.filter((s) => kinds.every((k) => s[k] >= s.frames * 0.9));
const hits = seen.map((s) => s.hit).filter((h) => h != null).map((h) => h * 1000).sort((a, b) => a - b);
console.log(`${seen.length} words; readable during their time: ${((100 * good.length) / seen.length).toFixed(1)} %`);
for (const k of kinds) console.log(`  ${k}: ${((100 * seen.filter((s) => s[k] >= s.frames * 0.9).length) / seen.length).toFixed(1)} %`);
console.log(`blow after the word is sung: median ${hits[hits.length >> 1]?.toFixed(0)} ms, p95 ${hits[Math.floor(hits.length * 0.95)]?.toFixed(0)} ms, worst ${hits.at(-1)?.toFixed(0)} ms, of ${hits.length}`);
for (const s of seen.filter((x) => !good.includes(x)).slice(0, 14)) console.log(`  ${s.t.toFixed(1)} s ${s.line} "${s.text}": ${kinds.filter((k) => s[k] < s.frames * 0.9).map((k) => `${k} ${Math.round((100 * s[k]) / s.frames)}%`).join(', ')}`);
