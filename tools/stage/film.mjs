// A film of the real page playing real songs, with their sound. The page runs in slow motion (its clock, timers and animations alike) while it
// is photographed, so every frame of the film is there however busy this machine is; what it shows is what a quick phone shows.
//   node tools/stage/film.mjs <out.mp4> <recording.jsonl>:<from s>:<for s>[:<audio.m4a>] ... [--size 821x1088] [--fps 30] [--slow 5] [--dpr 1]
import { createRequire } from 'module';
import { createServer } from 'http';
import { execFileSync } from 'child_process';
import fs from 'fs';
import os from 'os';
import path from 'path';
import { fileURLToPath } from 'url';
import { CPU, GPU, room } from './room.mjs';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const DATA = process.env.CUE_DATA || `${os.homedir()}/.local/share/velody/stage`;
const MUSIC = `${os.homedir()}/.local/share/velody/music`;
const WEB = path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web');
const args = process.argv.slice(2);
const option = (name, or) => {
  const i = args.indexOf(`--${name}`);
  return i < 0 ? or : args.splice(i, 2)[1];
};
const [W, H] = option('size', '821x1088').split('x').map(Number);
const FPS = Number(option('fps', 30));
const SLOW = Number(option('slow', 5));
const DPR = Number(option('dpr', 1));
const CRF = option('crf', '23');
const [out, ...parts] = args;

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
const work = fs.mkdtempSync(path.join(path.dirname(path.resolve(out)), 'film-'));
const films = [];
for (const [n, part] of parts.entries()) {
  const [file, from, length, sound] = part.split(':');
  const rows = fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
  const song = rows.filter((m) => m.type === 'data' && m.key === 'music').at(-1).value;
  const page = await browser.newPage({ viewport: { width: W, height: H }, deviceScaleFactor: DPR });
  page.on('pageerror', (e) => console.log('PAGE ERROR', String(e.stack || e).slice(0, 400)));
  page.on('console', (m) => m.type() === 'warning' && !/GPU stall|Driver Message/.test(m.text()) && console.log(m.text().slice(0, 300)));
  await page.addInitScript(() => {
    const now = performance.now.bind(performance);
    const [ask, later, often] = [requestAnimationFrame, setTimeout, setInterval].map((f) => f.bind(window));
    const clock = (window.__clock = { rate: 1, zero: 0, at: 0, now: () => clock.at + (now() - clock.zero) * clock.rate, set: (rate) => Object.assign(clock, { at: clock.now(), zero: now(), rate }) });
    performance.now = () => clock.now();
    window.requestAnimationFrame = (f) => ask(() => f(clock.now()));
    window.setTimeout = (f, ms = 0, ...a) => later(f, ms / clock.rate, ...a);
    window.setInterval = (f, ms = 0, ...a) => often(f, ms / clock.rate, ...a);
  });
  await page.goto(`http://127.0.0.1:${server.address().port}/?app=1`);
  await page.waitForFunction(() => window.__stage?.letters);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Animation.enable');
  await page.evaluate(([rows, from, id]) => { // what came before is given all at once, and then has two seconds to settle
    const player = (window.player = { zero: performance.now() - from * 1000, now: () => (performance.now() - player.zero) / 1000 });
    const left = rows.filter((m) => m.type !== 'play');
    const feed = () => {
      while (left.length && (left[0].dt ?? 0) <= player.now()) __stage.handle(left.shift());
    };
    for (const m of rows) if (m.type === 'data' && /^(music|space)$/.test(m.key)) m.value.id = id;
    const tell = () => velody.receive({ type: 'music', id, position: player.now() * 1000, playing: true });
    feed();
    tell();
    setInterval(tell, 250);
    setInterval(feed, 30);
  }, [rows, Number(from) - 2.5, song.id ?? 'song']);
  await page.waitForFunction((t) => player.now() >= t - 0.1, Number(from), { polling: 20 });
  await page.evaluate((r) => window.__clock.set(r), 1 / SLOW);
  await cdp.send('Animation.setPlaybackRate', { playbackRate: 1 / SLOW });
  await page.evaluate(() => __stage.pace.to(1)); // the film shows a phone that keeps up
  const dir = path.join(work, String(n));
  fs.mkdirSync(dir);
  let took = 0;
  for (let k = 0; k < length * FPS; k++) {
    const want = Number(from) + k / FPS;
    const t = await page.evaluate((want) => new Promise((ok) => {
      const look = () => (player.now() >= want ? ok(player.now()) : requestAnimationFrame(look));
      look();
    }), want);
    took = Math.max(took, t - want);
    await page.screenshot({ path: path.join(dir, `${String(k).padStart(5, '0')}.jpg`), type: 'jpeg', quality: 92 });
  }
  const audio = sound || path.join(MUSIC, path.basename(new URL(song.url, 'http://x').pathname));
  const film = path.join(work, `${n}.mp4`);
  execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-framerate', String(FPS), '-i', path.join(dir, '%05d.jpg'), ...(fs.existsSync(audio) ? ['-ss', from, '-t', length, '-i', audio, '-af', `afade=t=in:d=0.3,afade=t=out:st=${length - 0.5}:d=0.5`, '-c:a', 'aac', '-ar', '48000', '-ac', '2', '-b:a', '128k'] : []),
    '-c:v', 'libx264', '-preset', 'slow', '-crf', CRF, '-pix_fmt', 'yuv420p', '-vf', 'pad=ceil(iw/2)*2:ceil(ih/2)*2', '-t', length, film]);
  films.push(film);
  console.log(`${song.title}: ${length} s, a photograph at most ${(took * 1000).toFixed(0)} ms late${fs.existsSync(audio) ? '' : ', without sound'}`);
  await page.close();
}
await browser.close();
server.close();
fs.writeFileSync(path.join(work, 'list.txt'), films.map((f) => `file '${f}'`).join('\n'));
execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-f', 'concat', '-safe', '0', '-i', path.join(work, 'list.txt'), '-c', 'copy', '-movflags', '+faststart', out]);
fs.rmSync(work, { recursive: true });
console.log(`${out}: ${(fs.statSync(out).size / 1e6).toFixed(1)} MB`);
