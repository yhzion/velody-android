// The dancer and Velody side by side on the same counts, to be judged by eye. Everything it makes stays in <out>, never in the repository.
//   node tools/dance/beside.mjs <out> <scene.json> [strip|film|both]
// scene: { id, say, beats, lyrics, plan, from, seconds, video, offset, mirrored, audio }
import fs from 'fs';
import os from 'os';
import path from 'path';
import { createServer } from 'http';
import { createRequire } from 'module';
import { execFileSync } from 'child_process';
import { fileURLToPath } from 'url';
const require = createRequire(import.meta.url);
const { chromium } = require(process.env.PW ?? '/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = process.env.WEB || path.join(HERE, '../../backend/stage/web');
const [OUT, SCENE, what = 'both'] = process.argv.slice(2);
const s = JSON.parse(fs.readFileSync(SCENE, 'utf8'));
fs.mkdirSync(OUT, { recursive: true });
const PAGE = /const PAGE = `([\s\S]*?)`;\nconst server/.exec(fs.readFileSync(path.join(HERE, '../stage/dancesheet.mjs'), 'utf8'))[1].replace(/\\`/g, '`').replace(/\\\$/g, '$');
const server = createServer((q, r) => {
  const n = q.url.split('?')[0];
  if (n === '/') return r.setHeader('content-type', 'text/html').end(PAGE);
  const f = path.join(WEB, path.normalize(n));
  if (!fs.existsSync(f)) return r.writeHead(404).end();
  r.setHeader('content-type', { '.js': 'text/javascript', '.json': 'application/json' }[path.extname(f)] ?? 'application/octet-stream').end(fs.readFileSync(f));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true, args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist'] });
const page = await browser.newPage({ viewport: { width: 720, height: 720 } });
const errors = [];
page.on('pageerror', (e) => errors.push(String(e.stack || e).slice(0, 400)));
await page.goto(`http://127.0.0.1:${server.address().port}/`);
await page.waitForFunction(() => window.T);
await page.evaluate(async ({ beats, plan, lyrics, id, from }) => {
  await T.known.ready;
  T.v.place(360, 340, 125, true);
  const d = (T.v.dancer = new T.dance.Dancer(T.known));
  T.v.mood = 'dance';
  d.learn({ id, beats, lyrics }, plan);
  T.film = (t) => {
    const b = beats.beats, g = T.sig, was = g.beat;
    const i = Math.max(0, b.findLastIndex((x) => x <= t));
    const e = beats.energy[Math.min(beats.energy.length - 1, Math.floor(t * beats.fps))] ?? 0.6;
    Object.assign(g, { t, beat: i, phase: Math.min(1, Math.max(0, (t - b[i]) / ((b[i + 1] ?? b[i] + 0.5) - b[i]))), energy: e });
    Object.assign(g, { bass: e * Math.exp(-g.phase * 4), mid: 0.4, onset: Math.exp(-g.phase * 6), pulse: Math.exp(-g.phase * 3) });
    if (i !== was) T.v.beat(0.8, (i - d.score.first) % d.score.metre === 0);
    T.step(1 / 60);
    return d.now;
  };
  T.step(1 / 60);
}, s);
await page.waitForTimeout(1200);
await page.evaluate((from) => { for (let t = from - 2; t < from; t += 1 / 60) T.film(Math.max(0, t)); }, s.from);
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'beside-'));
const FPS = 30;
for (let i = 0; i < s.seconds * FPS; i++) {
  await page.evaluate(([a, b]) => { T.film(a); T.film(b); }, [s.from + i / FPS, s.from + (i + 0.5) / FPS]);
  await page.screenshot({ path: `${dir}/${String(i).padStart(5, '0')}.jpg`, type: 'jpeg', quality: 92 });
}
await browser.close();
server.close();
const run = (args) => execFileSync('ffmpeg', ['-y', '-v', 'error', ...args]);
const name = path.join(OUT, s.id);
const flip = s.mirrored ? 'hflip,' : '';
run(['-framerate', `${FPS}`, '-i', `${dir}/%05d.jpg`, ...(s.video ? ['-ss', `${s.from + s.offset}`, '-t', `${s.seconds}`, '-i', s.video] : []), '-ss', `${s.from}`, '-t', `${s.seconds}`, '-i', s.audio,
  '-filter_complex', s.video ? `[1:v]${flip}fps=${FPS},scale=-2:720,crop='min(iw,${s.crop ?? 720})':720,setsar=1[a];[a][0:v]hstack=shortest=1[v]` : '[0:v]null[v]', '-map', '[v]', '-map', `${s.video ? 2 : 1}:a`,
  '-c:v', 'libx264', '-crf', '21', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-shortest', '-movflags', '+faststart', `${name}.mp4`]);
if (what !== 'film') { // one picture a count
  const at = s.marks ?? Array.from({ length: 16 }, (_, i) => s.from + (i * s.seconds) / 16);
  const list = at.map((t) => Math.min(s.seconds * FPS - 1, Math.max(0, Math.round((t - s.from) * FPS))));
  run(['-i', `${name}.mp4`, '-vf', `select='${list.map((n) => `eq(n,${n})`).join('+')}',scale=-2:300,tile=4x${Math.ceil(list.length / 4)}`, '-fps_mode', 'vfr', '-frames:v', '1', `${name}.png`]);
}
fs.rmSync(dir, { recursive: true });
console.log(`${name}.mp4`, errors.slice(0, 3).join('\n'));
