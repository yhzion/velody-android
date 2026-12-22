// Plays the app's part for a recorded song: reports a jittery player position four times a second, pauses, resumes and
// seeks, and measures on the page how exactly the screen follows.
//   node tools/stage/songreplay.mjs [recording.jsonl] [--base http://127.0.0.1:8204]
import { createRequire } from 'module';
import fs from 'fs';
import os from 'os';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const args = process.argv.slice(2);
const at = args.indexOf('--base');
const BASE = at < 0 ? 'http://127.0.0.1:8204' : args.splice(at, 2)[1];
const RECORDINGS = process.env.RECORDINGS || `${os.homedir()}/.local/share/velody/stage/recordings`;
const all = fs.readFileSync(`${RECORDINGS}/${args[0] ?? 'ask-134213-claude-opus-5-6.jsonl'}`, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
const rows = all.slice(all.findIndex((m) => m.type === 'data' && m.key === 'music')).filter((m) => m.type !== 'play');
const music = rows[0].value;
music.id = 'song';
for (const l of music.lyrics) { // recordings from before syllables were timed get an even spacing, which the page must follow exactly
  const n = [...l.text.replace(/\s/g, '')].length;
  l.chars ??= Array.from({ length: n }, (_, i) => l.t + 0.1 + i * 0.17);
}

const browser = await chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true, args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization'] });
const page = await browser.newPage({ viewport: { width: 475, height: 751 } });
page.on('pageerror', (e) => console.log('PAGEERROR', String(e.stack || e).slice(0, 400)));
page.on('console', (m) => m.text().startsWith('cue failed') && console.log(m.text().slice(0, 200)));
const clocks = [];
page.on('websocket', (w) => w.on('framesent', (f) => {
  const m = JSON.parse(f.payload);
  if (m.type === 'clock') clocks.push(m);
}));
await page.goto(`${BASE}/?app=1`);
await page.waitForTimeout(1000);
await page.evaluate((list) => { for (const m of [{ type: 'moment' }, ...list]) __stage.handle(m); }, rows);
await page.evaluate(() => {
  const player = (window.player = { at: 0, since: performance.now(), playing: true, now: () => player.at + (player.playing ? performance.now() - player.since : 0) });
  player.tell = () => velody.receive({ type: 'music', id: 'song', position: player.now() + (Math.random() - 0.5) * 80, playing: player.playing });
  player.set = (ms, playing) => {
    Object.assign(player, { at: ms ?? player.now(), since: performance.now(), playing });
    player.tell();
  };
  player.tell();
  setInterval(player.tell, 250);
  window.seen = { units: [], drift: [], lines: [] };
  const lit = new WeakSet();
  const look = () => {
    const t = player.now() / 1000;
    if (player.playing) seen.drift.push(__stage.sig.t - t);
    for (const c of __stage.cues.values()) {
      if (c.lyric == null || c.leaving != null) continue;
      if (seen.lines.at(-1)?.line !== c.lyric) seen.lines.push({ line: c.lyric, from: t });
      for (const u of c.sung ?? []) if (u.on && !lit.has(u.u)) {
        lit.add(u.u);
        if (t - c.born < 1e6 && u.t > seen.lines.at(-1).from) seen.units.push(t - u.t);
      }
    }
    requestAnimationFrame(look);
  };
  requestAnimationFrame(look);
});
const show = (list) => {
  const s = list.map((v) => Math.abs(v) * 1000).sort((a, b) => a - b);
  return `n ${s.length}, median ${s[s.length >> 1]?.toFixed(0)} ms, p95 ${s[Math.floor(s.length * 0.95)]?.toFixed(0)} ms, max ${s.at(-1)?.toFixed(0)} ms`;
};
const state = () => page.evaluate(() => ({ t: +__stage.sig.t.toFixed(2), player: +(player.now() / 1000).toFixed(2), lines: [...__stage.cues.values()].filter((c) => c.lyric != null && c.leaving == null).map((c) => c.lyric), line: __stage.sig.line }));
await page.waitForTimeout(16000);
const seen = await page.evaluate(() => seen);
console.log('page clock against the player:', show(seen.drift));
console.log('syllable lit against its time:', show(seen.units));
console.log('lines on screen:', seen.lines.map((l) => `${l.line}@${l.from.toFixed(2)} (sung ${music.lyrics[l.line].t})`).join(', '));
await page.evaluate(() => player.set(null, false));
await page.waitForTimeout(300);
const a = await state();
await page.waitForTimeout(1500);
console.log('paused:', JSON.stringify(a), '1.5 s later', JSON.stringify(await state()));
await page.evaluate(() => player.set(player.now() + 9000, true));
await page.waitForTimeout(900);
console.log('9 s forward:', JSON.stringify(await state()));
await page.evaluate(() => player.set(6000, true));
await page.waitForTimeout(100);
await page.evaluate((list) => { for (const m of list) if (m.type === 'cue') __stage.handle(m); }, rows); // the performer sends again what is needed
await page.waitForTimeout(900);
console.log('back to 6 s:', JSON.stringify(await state()));
console.log('clock messages to the server:', clocks.length, JSON.stringify(clocks.slice(-4)));

// A line comes at the very moment the last one of its name leaves, as in every song: the stage has to know both until they are gone.
await page.evaluate(() => {
  __stage.handle({ type: 'moment' });
  __stage.handle({ type: 'cue', stream: 'again', seq: 1, xml: '<cue id="line" layer="text" place="0 0.1 1 0.2" at="t:0.5" until="t:2">먼저</cue>' });
  __stage.handle({ type: 'cue', stream: 'again', seq: 2, xml: '<cue id="line" layer="text" place="0 0.6 1 0.2" at="t:2">나중</cue>' });
});
await page.waitForTimeout(5000);
const forgotten = await page.evaluate(() => {
  const known = new Set([...__stage.cues.values(), ...__stage.queue.map((q) => q.set).filter(Boolean)].map((c) => c.root));
  return [...document.querySelectorAll('.cue')].filter((c) => !known.has(c)).map((c) => c.textContent.trim().slice(0, 30));
});
console.log('forgotten on the page:', forgotten.length, JSON.stringify(forgotten));
if (forgotten.length) process.exitCode = 1;
await browser.close();
