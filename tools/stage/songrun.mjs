// Plays a whole song on the real page as fast as it is sung and counts: late frames, what is made on the graphics card while the camera moves, how long
// the card draws, and when each letter lights up against when it is sung.
//   node tools/stage/songrun.mjs <recording.jsonl> [--size 1088x821@2.25] [--slow 4] [--from s] [--to s] [--web folder] [--lit]
// --web plays it with another checkout's page; --lit prints the letters that came latest. The numbers of a busy machine are not those of a quiet one: compare
// only what was measured side by side.
import fs from 'fs';
import { open } from './page.mjs';
const args = process.argv.slice(2);
const option = (name, or) => {
  const i = args.indexOf(`--${name}`);
  return i < 0 ? or : args.splice(i, 2)[1];
};
const [, W, H, DPR] = /^(\d+)x(\d+)@([\d.]+)$/.exec(option('size', '1088x821@2.25')).map(Number);
const [SLOW, FROM, WEB] = [Number(option('slow', 4)), Number(option('from', 0)), option('web', undefined)];
const until = option('to', '');
const rows = fs.readFileSync(args[0], 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)).filter(Boolean);
const song = rows.filter((m) => m.type === 'data' && m.key === 'music').at(-1).value;
const TO = Number(until || song.duration - 0.5);
const init = () => {
  // What is made anew, counted where it is asked for: [ms, call, bytes]
  window.__made = [];
  window.__card = { ns: 0, frames: 0, worst: 0 };
  const G = WebGL2RenderingContext.prototype;
  const count = (name, bytes) => {
    const real = G[name];
    G[name] = function (...a) {
      window.__made.push([performance.now(), name, bytes(a) || 0]);
      return real.apply(this, a);
    };
  };
  const size = (v) => (typeof v === 'number' ? v : v?.byteLength ?? 0);
  count('texStorage2D', (a) => a[3] * a[4] * 4);
  count('texStorage3D', (a) => a[3] * a[4] * a[5]);
  count('texImage2D', (a) => (a.length > 6 ? a[3] * a[4] * 4 : 0));
  count('renderbufferStorage', (a) => a[2] * a[3] * 4);
  count('renderbufferStorageMultisample', (a) => a[1] * a[3] * a[4] * 4);
  count('bufferData', (a) => size(a[1]));
  count('linkProgram', () => 0);
};
const { page, feed, close } = await open({ w: W, h: H, dpr: DPR, init, web: WEB });
const cdp = await page.context().newCDPSession(page);
await feed(rows, song);
await page.waitForFunction(() => !__stage.take || __stage.take.way, null, { timeout: 60000 });
await page.waitForTimeout(3000); // as long as a song waits at least
await cdp.send('Emulation.setCPUThrottlingRate', { rate: SLOW });
await page.evaluate((from) => {
  window.__gaps = [];
  window.__hits = {};
  let last = 0;
  const look = (now) => {
    requestAnimationFrame(look);
    if (last) window.__gaps.push([player.now(), now - last]);
    last = now;
    const t = player.now();
    for (const s of __stage.take?.verses.sheets ?? []) for (const l of s.type.lines.values()) if (l.name === 'line') for (const w of l.words) for (const [i, c] of w.letters.entries()) {
      if (__stage.take.verses.time < c.t || t > c.t + 1.5 || t < c.t - 0.5) continue;
      window.__hits[`${s.board.n} ${w.k} ${i}`] ??= [t - c.t, w.text, c.glyph.slot >= 0, s.shown];
    }
  };
  __stage.pace?.begin();
  player.to(from);
  requestAnimationFrame(look);
}, FROM);
const began = await page.evaluate(() => performance.now());
await page.waitForFunction((t) => player.now() >= t, TO, { polling: 200, timeout: (TO - FROM + 60) * 1000 });
const got = await page.evaluate(() => ({ gaps: window.__gaps.slice(3), made: window.__made, hits: Object.entries(window.__hits), pace: __stage.pace?.report() }));
await close();
const quantile = (list, p) => [...list].sort((a, b) => a - b)[Math.min(list.length - 1, Math.floor(list.length * p))] ?? 0;
const gaps = got.gaps.map((g) => g[1]);
const made = got.made.filter((m) => m[0] >= began);
const tenths = new Map();
for (const m of made) tenths.set(Math.floor(m[0] / 100), (tenths.get(Math.floor(m[0] / 100)) ?? 0) + 1);
const by = {};
for (const [, name, bytes] of made) by[name] = [(by[name]?.[0] ?? 0) + 1, Math.round(((by[name]?.[1] ?? 0) + bytes / 1e6) * 10) / 10];
console.log(JSON.stringify({ song: song.title, seconds: Math.round(TO - FROM), frames: gaps.length, over20: gaps.filter((g) => g > 20).length, over33: gaps.filter((g) => g > 34).length, over50: gaps.filter((g) => g > 51).length, p99: +quantile(gaps, 0.99).toFixed(1), worst: +Math.max(...gaps).toFixed(0),
  made: by, mostInATenth: Math.max(0, ...tenths.values()), step: got.pace?.step, at: got.pace?.at, drops: got.pace?.drops }));
console.log('longest:', got.gaps.sort((a, b) => b[1] - a[1]).slice(0, 8).map(([t, g]) => `${t.toFixed(1)}s ${g.toFixed(0)}`).join(', '));
const begun = new Set(song.lyrics.filter((l) => l.t < FROM + 1).map((l) => String(l.n))); // it was being sung already
got.hits = got.hits.filter(([k]) => !begun.has(k.split(' ')[0]));
const hits = got.hits.filter(([, h]) => h[2] && h[3]);
if (hits.length) {
  const ms = hits.map(([, h]) => h[0] * 1000);
  const all = song.lyrics.filter((l) => l.t > FROM && l.t < TO - 2).flatMap((l) => [...l.text.replace(/\s/g, '')]).length;
  console.log(`lit after it is sung: median ${quantile(ms, 0.5).toFixed(0)} ms, p95 ${quantile(ms, 0.95).toFixed(0)} ms, worst ${Math.max(...ms).toFixed(0)} ms, of ${hits.length} letters seen of ${all} in the song; not to be seen when sung ${got.hits.length - hits.length}`);
  if (args.includes('--lit')) for (const [k, h] of hits.sort((a, b) => b[1][0] - a[1][0]).slice(0, 10)) console.log('  ', k, h[1], `${(h[0] * 1000).toFixed(0)} ms`);
}
