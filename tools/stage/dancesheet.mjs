// Shows Velody's body to whoever wants to see it: poses side by side, dances as strips, or a film with music.
//   node tools/stage/dancesheet.mjs poses|strips|dances|film [out-dir] ...
import { createRequire } from 'module';
import { createServer } from 'http';
import { execFileSync } from 'child_process';
import fs from 'fs';
import os from 'os';
import path from 'path';
import { fileURLToPath } from 'url';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const WEB = process.env.WEB || path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web');
const DATA = process.env.CUE_DATA || path.join(os.homedir(), '.local/share/velody/stage');
const [what = 'poses', OUT = path.join(os.tmpdir(), 'velody-dance')] = process.argv.slice(2);
fs.mkdirSync(OUT, { recursive: true });

const PAGE = `<!doctype html><link rel=icon href=data:,><style>
body{margin:0;overflow:hidden;font:600 15px/1.3 "Noto Sans CJK KR",sans-serif;color:#dfe6ff}#stage{position:fixed;inset:0;background:#0a0c16}
.layer{position:absolute;inset:0;pointer-events:none}#velody{position:absolute;inset:0;width:100%;height:100%;pointer-events:none}#say{position:absolute;left:10px;top:8px}</style>
<div id=stage><div class=layer></div><svg id=velody xmlns="http://www.w3.org/2000/svg"><defs></defs></svg><div class=layer></div><div id=say></div></div>
<script type=module>
import { Velody } from './velody.js';
import * as body from './body.js';
import * as dance from './dance.js';
const sig = { t: 0, beat: -1, phase: 0, pulse: 0, down: 0, bar: 0, energy: 0, bass: 0, mid: 0, high: 0, onset: 0, section: 0, hit: 0, line: -1, lineP: 0, voice: 0, mic: 0 };
let t = 10;
const v = new Velody(document.getElementById('velody'), 'velody', { palette: ['#9fe8ff', '#b8a6ff', '#ff9ec7'] });
window.T = { v, body, dance, known: new dance.Repertoire(), sig,
  /** She holds the pose of a move at a count, without springs. */
  hold(move, count, limbs, mirrored = false) {
    const P = dance.sample(move, count, mirrored, new Float32Array(body.SIZE));
    v.act = { pose: P, armL: 1, armR: 1, legs: 1, trunk: 1, head: 1 };
    v.body.pose.set(P);
    v.body.speed.fill(0);
    v.body.angle = 0;
    for (let i = 0; i < 12; i++) v.body.solve(); // which way is up is found step by step
    Object.assign(v.limbs, { armL: 0, armR: 0, legs: 0, ...limbs });
    v.body.grow(v.limbs, 1);
    T.step(1 / 60);
  },
  step(dt) { t += dt; v.frame(t, dt, sig); }, settle(n = 90) { for (let i = 0; i < n; i++) T.step(1 / 60); } };
</script>`;
const server = createServer((q, r) => {
  const name = path.normalize(q.url.split('?')[0]);
  if (name === '/') return r.setHeader('content-type', 'text/html').end(PAGE);
  const f = name.startsWith('/media/') ? path.join(DATA, name.slice(7)) : path.join(WEB, name);
  if (!fs.existsSync(f)) return r.writeHead(404).end();
  r.setHeader('content-type', f.endsWith('.js') ? 'text/javascript' : f.endsWith('.json') ? 'application/json' : 'application/octet-stream').end(fs.readFileSync(f));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true,
  args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization'] });
const errors = [];
async function open(w, h, scale = 1, r = 0.31) {
  const page = await browser.newPage({ viewport: { width: w, height: h }, deviceScaleFactor: scale });
  page.on('pageerror', (e) => errors.push(String(e.stack || e).slice(0, 900)));
  page.on('console', (m) => ['error', 'warning'].includes(m.type()) && !/404/.test(m.text()) && errors.push(m.text().slice(0, 1500)));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.waitForFunction(() => window.T);
  await page.evaluate(([x, y, r]) => T.v.place(x, y, r, true), [w / 2, h / 2, Math.min(w, h) * r]);
  await page.evaluate(() => T.step(1 / 60));
  await page.waitForTimeout(900); // shaders compile beside the page
  return page;
}
const tile = (dir, cols, rows, out) => execFileSync('ffmpeg', ['-y', '-v', 'error', '-i', `${dir}/%04d.png`, '-vf', `tile=${cols}x${rows}`, '-frames:v', '1', out]);

const POSES = {
  rest: {}, 'arms wide': { handL: [-0.98, 0, 0.1], handR: [0.98, 0, 0.1] }, 'arms up': { handL: [-0.45, -0.88, 0], handR: [0.45, -0.88, 0], elbowL: 1, elbowR: 1 },
  'hands on hips': { handL: [-0.02, 0.58, 0.1], handR: [0.02, 0.58, 0.1], elbowL: 1, elbowR: 1 }, squat: { hips: [0, 30, 0], footL: [-0.5, 0, 0], footR: [0.5, 0, 0], kneeL: 0.8, kneeR: 0.8, handL: [-0.6, 0.3, 0.5], handR: [0.6, 0.3, 0.5] },
  'kick right': { hips: [-6, 1, 0], side: -0.2, footR: [1.0, 0.75, 0.2], kneeR: 0.8, handL: [-0.8, -0.4, 0], handR: [0.8, 0, 0] },
  'point up': { handR: [0.55, -0.83, 0], hips: [-8, 4, 0], handL: [0, 0.55, 0.1], elbowL: 1, shapeR: 'point', side: -0.15 },
  'turned right': { turn: 1.2, handL: [-0.3, 0.2, 0.8], handR: [0.4, 0.8, 0] }, 'back view': { turn: 3.14, handL: [-0.8, -0.3, 0], handR: [0.8, -0.3, 0] },
  'arms crossed': { handL: [0.55, 0.42, 0.45], handR: [-0.5, 0.36, 0.55], elbowL: 0.4, elbowR: 0.4 }, 'pointing at you': { handR: [0.1, 0.05, 0.98], shapeR: 'point', scaleR: 1.5 }, lunge: { hips: [22, 18, 0], footR: [0.75, 0, 0], footL: [-0.6, 0, 0], kneeR: 0.8, side: 0.3, handL: [-0.9, 0.3, 0], handR: [0.5, -0.8, 0] },
};
/** Every move of her repertoire as a strip, one sheet per style: `strips <out> [styles] [pictures per move] [px] [limbs]`. */
async function strips() {
  const [, , , , styles = '', cols = 12, px = 130, limbs = ''] = process.argv;
  const page = await open(+px, +px, 1, 0.29);
  const all = await page.evaluate(async () => { await T.known.ready; return T.known.styles; });
  for (const style of Object.keys(all).filter((s) => !styles || styles.split(',').includes(s))) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'velody-sheet-'));
    let n = 0;
    for (const name of all[style]) for (let i = 0; i < cols; i++) {
      await page.evaluate(([name, k, all]) => { const m = T.known.move(name); document.getElementById('say').textContent = k ? '' : name; T.hold(m, k * m.counts, all ? { armL: 1, armR: 1, legs: 1 } : null); }, [name, i / cols, limbs]);
      await page.screenshot({ path: `${dir}/${String(n++).padStart(4, '0')}.png` });
    }
    tile(dir, cols, all[style].length, `${OUT}/${style}.png`);
    fs.rmSync(dir, { recursive: true });
    console.log(`${OUT}/${style}.png`);
  }
}
/** One picture per dance, as somebody sees it who has to guess: its three moves one under the other, eight moments each, on a floor
 *  that stays where it is, with the count under each moment. `dances <out> [styles] [px] [limbs]` */
async function dances() {
  const [, , , , styles = '', px = 150, limbs = ''] = process.argv;
  const page = await open(+px, +px, 1, 0.2);
  await page.addStyleTag({ content: '#stage::after{content:"";position:absolute;left:0;right:0;top:71%;height:1px;background:#39406b}#say{left:0!important;right:0;top:auto!important;bottom:6px;text-align:center;opacity:.6}' });
  const all = await page.evaluate(async () => { await T.known.ready; return T.known.show; });
  for (const [style, names] of Object.entries(all).filter(([s]) => !styles || styles.split(',').includes(s))) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'velody-sheet-'));
    let n = 0;
    for (const name of names) for (let i = 0; i < 8; i++) {
      await page.evaluate(([name, i, limbs]) => {
        const m = T.known.move(name), c = i * (m.counts > 4 ? m.counts / 8 : 0.5), L = limbs && m.limbs;
        const round = Math.floor(c / m.counts), at = c - round * m.counts;
        document.getElementById('say').textContent = `${1 + Math.floor(c)}${c % 1 ? '+' : ''}`;
        T.hold(m, at, L ? { armL: +/arms|armL/.test(L), armR: +/arms|armR/.test(L), legs: +/legs/.test(L) } : null, !m.even && round % 2 === 1);
      }, [name, i, limbs]);
      await page.screenshot({ path: `${dir}/${String(n++).padStart(4, '0')}.png` });
    }
    tile(dir, 8, names.length, `${OUT}/strip-${style}.png`);
    fs.rmSync(dir, { recursive: true });
  }
  console.log(OUT);
}

/** A film of her dancing. `film <out> <scenes.json>`: [{ style | song, plan, beats, from, seconds, say, under }], 30 pictures a second. The
 *  sound is laid under it afterwards. */
async function film() {
  const list = JSON.parse(fs.readFileSync(process.argv[4], 'utf8'));
  const [W, H, FPS] = [720, 720, 30];
  const page = await open(W, H, 1, 0.2);
  await page.addStyleTag({ content: '#say{left:36px!important;top:30px!important;font-size:34px}#under{position:absolute;left:36px;top:80px;font-size:20px;opacity:.7}' });
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'velody-film-'));
  let n = 0;
  await page.evaluate(async () => {
    await T.known.ready;
    document.getElementById('stage').append(Object.assign(document.createElement('div'), { id: 'under' }));
    T.v.dancer = new T.dance.Dancer(T.known);
    T.v.mood = 'dance';
  });
  for (const scene of list) {
    await page.evaluate(({ beats, plan, style, lyrics, id, say, under, from, colors }) => {
      const d = T.v.dancer;
      d.forget();
      d.learn({ id: id ?? style, beats, lyrics }, plan);
      if (style) { // its three moves, a third of the time each
        const each = Math.floor(d.score.total / 3), names = T.known.show[style];
        d.score.slots = names.map((name, i) => ({ from: i * each, counts: i < 2 ? each : d.score.total, name, is: 'hook', mirrored: false, scale: 1, limbs: T.dance.grown(T.known.moves[name].limbs) }));
      }
      if (colors) T.v.setPalette(colors, true);
      document.getElementById('say').textContent = say;
      document.getElementById('under').textContent = under ?? '';
      T.film = (t) => {
        const b = beats.beats;
        let i = b.findLastIndex((x) => x <= t);
        const s = T.sig, was = s.beat;
        i = Math.max(0, i);
        const e = beats.energy[Math.min(beats.energy.length - 1, Math.floor(t * beats.fps))] ?? 0.6;
        s.t = t;
        s.beat = i;
        s.phase = Math.min(1, Math.max(0, (t - b[i]) / ((b[i + 1] ?? b[i] + 0.5) - b[i])));
        Object.assign(s, { energy: e, bass: e * Math.exp(-s.phase * 4), mid: 0.4, onset: Math.exp(-s.phase * 6), pulse: Math.exp(-s.phase * 3) });
        if (i !== was) T.v.beat(0.8, (i - d.score.first) % d.score.metre === 0);
        T.step(1 / 60);
      };
      for (let t = from - 1; t < from; t += 1 / 60) T.film(Math.max(0, t));
    }, scene);
    for (let i = 0; i < scene.seconds * FPS; i++) {
      await page.evaluate(([a, b]) => { T.film(a); T.film(b); }, [scene.from + i / FPS, scene.from + (i + 0.5) / FPS]);
      await page.screenshot({ path: `${dir}/${String(n++).padStart(5, '0')}.jpg`, type: 'jpeg', quality: 92 });
    }
    console.log(scene.say, n);
  }
  execFileSync('ffmpeg', ['-y', '-v', 'error', '-framerate', String(FPS), '-i', `${dir}/%05d.jpg`, '-c:v', 'libx264', '-crf', '21', '-preset', 'slow', '-pix_fmt', 'yuv420p', `${OUT}/film-silent.mp4`]);
  fs.rmSync(dir, { recursive: true });
  console.log(`${OUT}/film-silent.mp4`);
}
const scenes = {
  dances,
  film,
  strips,
  async poses() {
    const page = await open(300, 300, 2);
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'velody-sheet-'));
    let n = 0;
    for (const limbs of [{ armL: 0, armR: 0, legs: 0 }, { armL: 1, armR: 1, legs: 1 }]) for (const [name, spec] of Object.entries(POSES)) {
      await page.evaluate(([name, spec, limbs]) => { Object.assign(T.v.limbs, limbs); T.v.act = { pose: T.body.pose(spec), armL: 1, armR: 1, legs: 1, trunk: 1, head: 1, shapeL: spec.shapeL, shapeR: spec.shapeR, scaleR: spec.scaleR }; document.getElementById('say').textContent = name; T.settle(); }, [name, spec, limbs]);
      await page.screenshot({ path: `${dir}/${String(n++).padStart(4, '0')}.png` });
    }
    tile(dir, 6, Math.ceil(n / 6), `${OUT}/poses.png`);
    console.log(`${OUT}/poses.png`);
  },
};
await scenes[what]();
await browser.close();
server.close();
if (errors.length) {
  console.log('PAGE ERRORS\n' + [...new Set(errors)].join('\n'));
  process.exit(1);
}
