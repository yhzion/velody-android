// Looks at a song's take at single moments: photographs of the real page, wound to them, on one sheet.
//   node tools/stage/takesheet.mjs <recording.jsonl> <out.jpg | -> <t,t,t | every:<s> | lines | from-to/n> [--size 1088x821] [--dpr 1] [--cols 4] [--keep folder]
// `lines` is the middle of every line while it is sung; kept in a folder, typeread.py reads them by machine.
import { createRequire } from 'module';
import { execFileSync } from 'child_process';
import fs from 'fs';
import os from 'os';
import path from 'path';
import { open } from './page.mjs';
const args = process.argv.slice(2);
const option = (name, or) => {
  const i = args.indexOf(`--${name}`);
  return i < 0 ? or : args.splice(i, 2)[1];
};
const [W, H] = option('size', '1088x821').split('x').map(Number);
const [DPR, COLS, KEEP, WIDE] = [Number(option('dpr', 1)), Number(option('cols', 4)), option('keep', ''), Number(option('wide', 640))];
const [file, out, when] = args;
const rows = fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)).filter(Boolean);
const song = rows.filter((m) => m.type === 'data' && m.key === 'music').at(-1).value;
const times = when.startsWith('every:') ? Array.from({ length: Math.floor(song.duration / when.slice(6)) }, (_, k) => (k + 0.5) * when.slice(6)) : when === 'lines' ? song.lyrics.map((l) => (l.t + Math.min(l.end, l.chars.at(-1) + 0.3)) / 2)
  : when.includes('/') ? Array.from({ length: Number(when.split('/')[1]) }, (_, k, [a, b, n] = [...when.split('/')[0].split('-').map(Number), Number(when.split('/')[1])]) => a + ((b - a) * k) / Math.max(1, n - 1)) : when.split(',').map(Number);
const { page, close, feed } = await open({ w: W, h: H, dpr: DPR });
await feed(rows, song);
const dir = KEEP || fs.mkdtempSync(path.join(process.env.TMPDIR || os.tmpdir(), 'sheet-'));
fs.mkdirSync(dir, { recursive: true });
await page.evaluate((t) => player.to(t), Math.max(0, times[0] - 1));
await page.waitForFunction(() => __stage.take?.way, null, { timeout: 60000 });
for (const [k, t] of times.entries()) {
  await page.evaluate((t) => player.to(Math.max(0, t - 2.4)), t); // the last seconds before it is played, so that everything is on its way
  await page.waitForFunction((t) => player.now() >= t && __stage.take.sets.get(__stage.take.way.scene(t))?.done, t, { polling: 'raf' });
  await page.screenshot({ path: path.join(dir, `${String(k).padStart(3, '0')}.jpg`), type: 'jpeg', quality: 92 });
}
if (KEEP && when === 'lines') fs.writeFileSync(path.join(dir, 'lines.json'), JSON.stringify(song.lyrics.map((l, k) => ({ n: String(k).padStart(3, '0'), text: l.text }))));
await close();
if (out !== '-') {
  const n = Math.ceil(times.length / COLS);
  execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-framerate', '1', '-i', path.join(dir, '%03d.jpg'), '-vf', `scale=${WIDE}:-2,tile=${COLS}x${n}:padding=4`, '-frames:v', '1', '-q:v', '3', out]);
}
if (!KEEP) fs.rmSync(dir, { recursive: true });
