// Sixteen moments of what she dances to a song, for people or models who have to name it: a white shape on black, or as she is drawn.
//   [WEB=<another copy of the page>] node tools/dance/silhouettes.mjs <out> <shape|drawn> <scene.json> ...      (scenes as in beside.mjs)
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
const [OUT, how, ...scenes] = process.argv.slice(2);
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
for (const file of scenes) {
  const s = JSON.parse(fs.readFileSync(file, 'utf8'));
  const page = await browser.newPage({ viewport: { width: 300, height: 300 } });
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.waitForFunction(() => window.T);
  await page.evaluate(async ({ beats, plan, lyrics, id }) => {
    await T.known.ready;
    T.v.place(150, 140, 42, true);
    const d = (T.v.dancer = new T.dance.Dancer(T.known));
    T.v.mood = 'dance';
    d.learn({ id, beats, lyrics }, plan);
    T.film = (t) => {
      const b = beats.beats, i = Math.max(0, b.findLastIndex((x) => x <= t));
      Object.assign(T.sig, { t, beat: i, phase: Math.min(1, Math.max(0, (t - b[i]) / ((b[i + 1] ?? b[i] + 0.5) - b[i]))), energy: 0.7, bass: 0.3, mid: 0.4, onset: 0, pulse: 0 });
      T.step(1 / 60);
    };
    T.step(1 / 60);
  }, s);
  await page.waitForTimeout(1200);
  if (how === 'shape') await page.evaluate(() => { T.v.painter.mask.draw = () => {}; }); // no face
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'shape-'));
  let t = Math.max(0, s.marks[0] - 2);
  for (let i = 0; i < s.marks.length; i++) {
    await page.evaluate(([a, b]) => { for (let t = a; t < b; t += 1 / 60) T.film(t); }, [t, s.marks[i]]);
    t = s.marks[i];
    await page.screenshot({ path: `${dir}/${String(i).padStart(2, '0')}.png` });
  }
  await page.close();
  execFileSync('ffmpeg', ['-y', '-v', 'error', '-i', `${dir}/%02d.png`, '-vf', `${how === 'shape' ? "format=gray,lut=y='if(gt(val,112),255,0)'," : ''}tile=8x2:padding=4:color=gray`, '-frames:v', '1', path.join(OUT, `strip-${s.id}.png`)]);
  fs.rmSync(dir, { recursive: true });
}
await browser.close();
server.close();
