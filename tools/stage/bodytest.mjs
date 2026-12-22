// Films Velody alone, frame by frame on a clock of its own, and lays the frames out as strips to look at.
//   node tools/stage/bodytest.mjs moods|turns|voice|dance|kids|forms|sizes|gaze|cost|all [out-dir]
// `cost` measures the main thread at 4x CPU throttling, on the real clock.
import { createRequire } from 'module';
import { createServer } from 'http';
import { execFileSync } from 'child_process';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const [what = 'all', OUT = '/tmp/velody-body'] = process.argv.slice(2);
const WEB = path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web');
const PORT = 8205;
const W = 300;
const H = 300;
fs.mkdirSync(OUT, { recursive: true });

const PAGE = `<!doctype html><link rel=icon href=data:,><style>
body{margin:0;overflow:hidden}#stage{position:fixed;inset:0;background:#0a0c16;--c1:#9fe8ff;--c2:#b8a6ff;--c3:#ff9ec7}
.layer{position:absolute;inset:0;pointer-events:none}#velody{position:absolute;inset:0;width:100%;height:100%;pointer-events:none}</style>
<div id=stage><div class=layer></div><svg id=velody xmlns="http://www.w3.org/2000/svg"><defs></defs></svg><div class=layer></div></div>
<script type=module>
import { Velody, VELODY_MOODS } from './velody.js';
const root = document.getElementById('velody');
const all = new Map();
const sig = { t: 0, beat: -1, phase: 0, pulse: 0, down: 0, bar: 0, energy: 0, bass: 0, mid: 0, high: 0, onset: 0, section: 0, hit: 0, line: -1, lineP: 0, voice: 0, mic: 0 };
let t = 10;
const T = { Velody, VELODY_MOODS, all, sig, hooks: [],
  add(id, opts) { const v = new Velody(root, id, opts); all.set(id, v); return v; },
  wear(v, svg) {
    const tpl = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    tpl.innerHTML = svg;
    const g = document.createElementNS('http://www.w3.org/2000/svg', 'g');
    g.append(...tpl.childNodes);
    v.setProps(svg ? [g] : []);
  },
  tempo(bpm, at) { // a plain 4/4 song with bass on the beat
    const b = at * bpm / 60, n = Math.floor(b), p = b - n;
    if (n !== sig.beat) { all.forEach((v) => v.beat(n % 4 ? .75 : 1, n % 4 === 0)); }
    Object.assign(sig, { t: at, beat: n, phase: p, pulse: Math.exp(-p * 3), bass: .9 * Math.exp(-p * 4), energy: .75, mid: .5, onset: Math.exp(-p * 6), bar: (n % 4 + p) / 4 });
  },
  speech(at, seed) { // levels like those of the app: smoothed syllables with pauses
    const s = (x) => { const w = Math.max(0, Math.sin(x * 9 + Math.sin(x * 3.1 + seed) * 2)) * (.6 + .4 * Math.sin(x * 23 + seed)); return Math.min(1, w * (Math.sin(x * 1.3 + seed) > -.55 ? 1 : .03)); };
    return Array.from({ length: 32 }, (_, i) => s(at - (31 - i) * .024));
  },
  step(dt) { t += dt; for (const h of T.hooks) h(t, dt); for (const [id, v] of all) if (!v.frame(t, dt, sig)) { v.dispose(); all.delete(id); } },
  get t() { return t; },
};
window.T = T;
</script>`;

const server = createServer((q, r) => {
  const name = q.url.split('?')[0];
  if (name === '/') return r.setHeader('content-type', 'text/html').end(PAGE);
  const f = path.join(WEB, path.normalize(name));
  if (!fs.existsSync(f)) return r.writeHead(404).end();
  r.setHeader('content-type', f.endsWith('.js') ? 'text/javascript' : 'application/octet-stream').end(fs.readFileSync(f));
}).listen(PORT, '127.0.0.1');
const browser = await chromium.launch({
  executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true,
  args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization'],
});
const errors = [];

async function open(w = W, h = H, scale = 1) {
  const page = await browser.newPage({ viewport: { width: w, height: h }, deviceScaleFactor: scale });
  page.on('pageerror', (e) => errors.push(String(e.stack || e).slice(0, 900)));
  page.on('console', (m) => ['error', 'warning'].includes(m.type()) && errors.push(m.text().slice(0, 300)));
  await page.goto(`http://127.0.0.1:${PORT}/`);
  await page.waitForFunction(() => window.T);
  await page.evaluate(({ w, h }) => { T.base = T.add('velody', {}); T.base.place(w / 2, h / 2, Math.min(w, h) * 0.24, true); }, { w, h });
  await page.waitForTimeout(700); // shaders compile beside the page
  return page;
}

/** Steps the clock and films: `every` seconds between pictures, `cols` pictures in a row. */
async function film(page, name, rows, { cols = 12, every = 1 / 12 } = {}) {
  const dir = fs.mkdtempSync('/tmp/velody-film-');
  let n = 0;
  for (const row of rows) {
    await page.evaluate(row.before, row.arg);
    for (let i = 0; i < (row.settle ?? 0); i++) await page.evaluate(() => T.step(1 / 60));
    for (let i = 0; i < cols; i++) {
      const steps = Math.max(1, Math.round(every * 60));
      // real time has to pass as well: drawings are decoded and timers run on it
      await page.evaluate(async ({ steps, real }) => { for (let s = 0; s < steps; s++) { T.step(1 / 60); if (real) await new Promise((r) => setTimeout(r, 1000 / 60)); } }, { steps, real: row.real });
      if (row.during) await page.evaluate(row.during, i);
      await page.screenshot({ path: `${dir}/${String(n++).padStart(4, '0')}.png` });
    }
  }
  const out = `${OUT}/${name}.png`;
  execFileSync('ffmpeg', ['-y', '-v', 'error', '-i', `${dir}/%04d.png`, '-vf', `tile=${cols}x${rows.length}`, '-frames:v', '1', out]);
  fs.rmSync(dir, { recursive: true });
  console.log(out);
}

const scenes = {
  async moods() {
    const page = await open();
    const moods = await page.evaluate(() => T.VELODY_MOODS);
    await film(page, 'moods', moods.map((m) => ({ before: (x) => { T.base.mood = x; }, arg: m, settle: 6 })), { cols: 10, every: 0.22 });
    await page.close();
  },
  async turns() { // the moment of change, at 30 pictures a second
    const page = await open();
    const pairs = [['calm', 'surprise'], ['surprise', 'happy'], ['happy', 'think'], ['think', 'talk'], ['talk', 'sleepy'], ['sleepy', 'listen']];
    await film(page, 'turns', pairs.map(([, to]) => ({ before: (x) => { for (let i = 0; i < 90; i++) T.step(1 / 60); T.base.mood = x; }, arg: to })), { cols: 14, every: 1 / 30 });
    await film(page, 'travel', [
      { before: () => { T.base.mood = 'calm'; for (let i = 0; i < 60; i++) T.step(1 / 60); T.base.place(60, 60, 34); } },
      { before: () => { for (let i = 0; i < 60; i++) T.step(1 / 60); T.base.place(230, 220, 60); } },
    ], { cols: 14, every: 1 / 24 });
    await page.close();
  },
  async voice() {
    const page = await open();
    await page.evaluate(() => {
      T.hooks.push((t) => {
        const wave = T.speech(t, 1);
        const zero = Array(32).fill(0);
        const s = T.state ?? 'idle';
        T.base.voice({ type: 'voice', state: s, mic: s === 'listening' ? wave[31] : 0, voice: s === 'speaking' ? wave[31] : 0, micWave: s === 'listening' ? wave : zero, voiceWave: s === 'speaking' ? wave : zero });
      });
    });
    await film(page, 'voice', ['listening', 'listening', 'thinking', 'speaking', 'speaking', 'idle'].map((s) => ({ before: (x) => { T.state = x; }, arg: s, settle: 10 })), { cols: 12, every: 1 / 12 });
    await page.evaluate(() => { document.getElementById('stage').style.background = '#f6f1e7'; });
    await film(page, 'voice-light', ['listening', 'speaking'].map((s) => ({ before: (x) => { T.state = x; }, arg: s, settle: 20 })), { cols: 12, every: 1 / 12 });
    await page.close();
  },
  async dance() {
    const page = await open();
    await page.evaluate(() => { T.base.mood = 'dance'; T.base.setPalette(['#FFB054', '#FF3D81', '#7DF0FF']); let at = 0; T.hooks.push((t, dt) => { at += dt; T.tempo(118, at); }); T.skip = (b) => { at = b * 60 / 118; }; });
    // four moves, one bar each, every picture an eighth of a beat apart or so
    await film(page, 'dance', [0, 8, 16, 24, 30].map((b) => ({ before: (x) => { T.skip(x - 2); while (T.sig.beat < x) T.step(1 / 60); }, arg: b })), { cols: 16, every: 60 / 118 / 8 });
    await page.close();
  },
  async kids() {
    const page = await open(420, 300);
    const kid = (id, x, y, r, palette) => page.evaluate((a) => { const k = T.add(a.id, { palette: a.palette, parent: T.base }); k.bud(T.t); k.mood = 'happy'; k.place(a.x, a.y, a.r); }, { id, x, y, r, palette });
    await page.evaluate(() => T.base.place(130, 160, 62, true));
    await film(page, 'bud', [{ before: () => { const k = T.add('a', { palette: ['#fff0b8', '#ffb340', '#ff6a3d'], parent: T.base }); k.bud(T.t); k.place(320, 100, 36); } }, { before: () => {} }], { cols: 12, every: 1 / 24 });
    await film(page, 'merge', [{ before: () => T.all.get('a').leave(T.t) }, { before: () => {} }, { before: () => {} }], { cols: 12, every: 1 / 24 });
    await kid('one', 290, 80, 30, ['#d5ffe0', '#5fe0a0', '#1f9f8a']);
    await kid('two', 350, 180, 26, ['#fff0b8', '#ffb340', '#ff6a3d']);
    await kid('three', 250, 240, 34, ['#ffd6f2', '#ff7ac0', '#a04bff']);
    await kid('four', 370, 80, 22, ['#e4f0ff', '#7fb0ff', '#4050e0']);
    await film(page, 'family', [{ before: () => {} }, { before: () => {}, settle: 90 }], { cols: 8, every: 0.16 });
    await page.close();
  },
  async forms() {
    const page = await open();
    const heart = '<path d="M0 74C-70 30-88-8-70-42C-52-72-14-68 0-36C14-68 52-72 70-42C88-8 70 30 0 74Z" fill="#ff3d6e"/>';
    const hat = '<g><path d="M-46-40Q-40-96 0-98Q40-96 46-40Z" fill="#26365e"/><path d="M-62-38Q0-58 62-38Q66-30 58-28Q0-46-58-28Q-66-30-62-38Z" fill="#ffb340"/></g><circle r="110" fill="#ffd98a" opacity=".35"/>';
    const star = '<path d="M0-92L26-34L88-28L41 13L55 75L0 42L-55 75L-41 13L-88-28L-26-34Z" fill="#ffd24a"/><circle cx="60" cy="-70" r="7" fill="#fff"/>';
    const moon = '<path d="M30-80A82 82 0 1 0 30 80A66 66 0 1 1 30-80Z" fill="#ffe9a8"/>';
    const cloud = '<path d="M-62 42C-104 40-104-14-62-16C-58-64 6-74 22-38C54-58 88-30 74-4C108 4 100 42 66 42Z" fill="#dfe9f7"/><g stroke="#69b7ff" stroke-width="5" stroke-linecap="round"><path d="M-40 58l-6 22M0 58l-6 22M40 58l-6 22"/></g>';
    for (const [name, list] of [['wear', [hat, '']], ['become', [heart, star, moon, cloud, hat, '']]]) {
      await film(page, name, list.map((svg) => ({ before: (x) => T.wear(T.base, x), arg: svg, real: true })), { cols: 12, every: 1 / 15 });
    }
    await page.close();
  },
  async sizes() {
    const page = await open(900, 620, 2);
    for (const [name, bg] of [['dark', '#0a0c16'], ['white', '#ffffff'], ['violet', '#b8a6ff'], ['red', '#d6323c'], ['photo', 'linear-gradient(120deg,#223b22,#c9b37a 40%,#7aa7c9 70%,#fff)']]) {
      await page.evaluate((bg) => {
        document.getElementById('stage').style.background = bg;
        if (!T.sized) { T.sized = 1; T.base.place(230, 300, 200, true); for (const [i, r] of [30, 22, 45, 60].entries()) { const v = T.add(`s${i}`, { palette: [['#9fe8ff', '#b8a6ff', '#ff9ec7'], ['#F6E7C8', '#E9B872', '#1F5A5E'], ['#1F5A5E', '#14213D', '#9E2B25'], ['#FF3D81', '#FFB45C', '#FFE0B8']][i] }); v.place(520 + (i % 2) * 220, 150 + (i >> 1) * 270, r, true); } }
        for (let i = 0; i < 40; i++) T.step(1 / 60);
      }, bg);
      await page.screenshot({ path: `${OUT}/sizes-${name}.png` });
      console.log(`${OUT}/sizes-${name}.png`);
    }
    await page.close();
  },
  async gaze() {
    const page = await open();
    await film(page, 'gaze', [[20, 20], [280, 150], [150, 285], [150, 140]].map((to) => ({ before: ([x, y]) => T.base.look(x, y), arg: to })), { cols: 12, every: 1 / 30 });
    await film(page, 'touch', [{ before: () => { for (let i = 0; i < 90; i++) T.step(1 / 60); T.base.touch(190, 130); } }], { cols: 14, every: 1 / 24 });
    await page.close();
  },
  async cost() {
    const page = await open(475, 751, 2.5);
    const cdp = await page.context().newCDPSession(page);
    await cdp.send('Performance.enable');
    const cases = {
      'nothing at all': () => { T.kept = T.step; T.step = () => {}; }, // what the browser and this loop cost by themselves
      calm: () => { T.step = T.kept; },
      voice: () => { T.hooks.push((t) => T.base.voice({ state: 'listening', mic: 0.5, voice: 0, micWave: T.speech(t, 1), voiceWave: Array(32).fill(0) })); },
      dance: () => { T.hooks.length = 0; T.base.voice({ state: 'idle', mic: 0, voice: 0, micWave: [], voiceWave: [] }); T.base.mood = 'dance'; T.hooks.push((t) => T.tempo(120, t)); },
      worn: () => T.wear(T.base, '<path d="M-46-40Q-40-96 0-98Q40-96 46-40Z" fill="#26365e"/><path d="M-62-38Q0-58 62-38Q66-30 58-28Q0-46-58-28Q-66-30-62-38Z" fill="#ffb340"/>'),
      morphing: () => { const a = '<path d="M0 74C-70 30-88-8-70-42C-52-72-14-68 0-36C14-68 52-72 70-42C88-8 70 30 0 74Z" fill="#ff3d6e"/>'; let k = 0; T.turning = setInterval(() => T.wear(T.base, k++ % 2 ? '' : a), 700); },
      'four children': () => { clearInterval(T.turning); T.wear(T.base, ''); for (let i = 0; i < 4; i++) { const k = T.add(`k${i}`, { parent: T.base }); k.bud(T.t); k.place(80 + i * 100, 620, 32); } },
    };
    for (const [name, setup] of Object.entries(cases)) {
      await cdp.send('Emulation.setCPUThrottlingRate', { rate: 1 });
      await page.evaluate(setup);
      await cdp.send('Emulation.setCPUThrottlingRate', { rate: 4 });
      const total = async () => Object.fromEntries((await cdp.send('Performance.getMetrics')).metrics.map((m) => [m.name, m.value]));
      const m0 = await total();
      const r = await page.evaluate(() => new Promise((done) => {
        const cost = [];
        const t0 = performance.now();
        let last = t0;
        const loop = (ts) => {
          const a = performance.now();
          T.step(Math.min(0.05, Math.max(0.001, (ts - last) / 1000)));
          last = ts;
          queueMicrotask(() => { // behind the painter's own microtask
            cost.push(performance.now() - a);
            if (a - t0 < 4000) requestAnimationFrame(loop);
            else { cost.sort((x, y) => x - y); done({ n: cost.length, mean: cost.reduce((x, y) => x + y) / cost.length, p50: cost[cost.length >> 1], p95: cost[Math.floor(cost.length * 0.95)], max: cost.at(-1) }); }
          });
        };
        requestAnimationFrame(loop);
      }));
      const m1 = await total();
      const all = ((m1.TaskDuration - m0.TaskDuration) * 1000) / r.n;
      console.log(name.padEnd(14), `script ${r.mean.toFixed(2)} ms mean, ${r.p50.toFixed(2)} p50, ${r.p95.toFixed(2)} p95, ${r.max.toFixed(1)} max | whole main thread ${all.toFixed(2)} ms/frame | ${(r.n / 4).toFixed(0)} fps`);
    }
    await page.close();
  },
};

for (const name of what === 'all' ? Object.keys(scenes) : what.split(',')) await scenes[name]();
await browser.close();
server.close();
if (errors.length) {
  console.log('PAGE ERRORS\n' + [...new Set(errors)].join('\n'));
  process.exit(1);
}
