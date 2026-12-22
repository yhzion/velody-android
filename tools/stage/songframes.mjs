// Plays a recorded performance to the stage and looks at it: a frame shortly after every line has been sung through, at line
// changes and on beats, plus what a reader would miss: words that are not lit when they are sung, lines left behind or cut off.
//   node songframes.mjs <recording.jsonl> <out dir> [475x751] [from s] [to s]
import { createRequire } from 'module';
import fs from 'fs';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const [file, out, size = '475x751', from = '0', to = '1e9'] = process.argv.slice(2);
const [width, height] = size.split('x').map(Number);
const rows = fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map((r) => JSON.parse(r));
const music = rows.filter((m) => m.type === 'data' && m.key === 'music').at(-1).value;
fs.mkdirSync(out, { recursive: true });
const browser = await chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true,
  args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization', '--autoplay-policy=no-user-gesture-required', '--mute-audio'] });
const page = await browser.newPage({ viewport: { width, height }, bypassCSP: true });
page.on('pageerror', (e) => console.log('PAGE ERROR', String(e.stack || e).slice(0, 300)));
page.on('console', (m) => { if (m.type() === 'warning') console.log('warning', m.text().slice(0, 200)); });
await page.goto(`http://127.0.0.1:${process.env.CUE_PORT || 8208}/?app=0`);
await page.waitForTimeout(800);
const url = process.env.AUDIO || music.url.replace(/^https?:\/\/[^/]+/, '').replace(/\?.*/, '');
await page.evaluate(([rows, url, start]) => {
  for (const m of rows) if (m.type !== 'play') __stage.handle(m.key === 'music' ? { ...m, value: { ...m.value, url } } : m);
  // The page is watched from inside, frame by frame: when each word lights up against when it is sung.
  window.__lit = {};
  const watch = () => {
    const t = __stage.media.audio?.currentTime ?? 0;
    for (const c of __stage.cues.values()) if (c.lyric != null && c.leaving == null) c.units.forEach((u, k) => {
      if (u.classList.contains('on')) (window.__lit[c.lyric] ??= [])[k] ??= t - (c.sung?.[k]?.t ?? NaN);
    });
    requestAnimationFrame(watch);
  };
  watch();
  __stage.handle({ type: 'play' });
  if (start) __stage.media.audio.currentTime = start;
}, [rows, url, Number(from)]);
const state = () => page.evaluate(() => {
  const t = __stage.media.audio?.currentTime ?? 0;
  const lines = [];
  const other = [];
  for (const c of __stage.cues.values()) {
    if (c.layer === 'text' && c.lyric == null && c.leaving == null) other.push(c.body.textContent.trim().replace(/\s+/g, ' '));
    if (c.layer !== 'text' || !c.units?.length) continue;
    const seen = c.units.map((u, k) => {
      let o = 1;
      for (let e = u; e && e.nodeType === 1; e = e.parentElement) o *= parseFloat(getComputedStyle(e).opacity);
      const r = u.getBoundingClientRect();
      return { on: u.classList.contains('on'), o, h: r.height, cut: r.left < -2 || r.top < -2 || r.right > innerWidth + 2 || r.bottom > innerHeight + 2 };
    });
    const on = seen.filter((u) => u.on);
    lines.push({ line: c.lyric, leaving: c.leaving != null, text: c.body.textContent.trim().replace(/\s+/g, ' '), on: on.length, of: seen.length,
      faint: on.filter((u) => u.o < 0.6).length, cut: seen.filter((u) => u.o > 0.3 && u.cut).length, px: Math.round(Math.max(0, ...seen.map((u) => u.h))) });
  }
  const v = __stage.velodies.get('velody').pos;
  const crossed = []; // sung words that lie over her body
  for (const c of __stage.cues.values()) if (c.lyric != null && c.leaving == null) for (const u of c.units) {
    const r = u.getBoundingClientRect();
    const [x, y] = [Math.max(r.left, Math.min(v.x, r.right)), Math.max(r.top, Math.min(v.y, r.bottom))];
    if (u.classList.contains('on') && Math.hypot(x - v.x, y - v.y) < v.r * 0.9) crossed.push(u.textContent);
  }
  return { t, lines, other, crossed, paused: __stage.media.audio?.paused, frames: window.__frames() };
});
/** How clearly the sung words stand out: the frame with them against the frame without them, as a WCAG contrast ratio. */
async function contrast(line) {
  const boxes = await page.evaluate((line) => {
    const c = [...__stage.cues.values()].find((c) => c.lyric === line && c.leaving == null);
    return c ? c.units.map((u) => u.getBoundingClientRect()).filter((r) => r.width > 2).map((r) => [r.x, r.y, r.width, r.height]) : [];
  }, line);
  if (!boxes.length) return null;
  const shot = async () => (await page.screenshot({ type: 'png' })).toString('base64');
  const hide = (v) => page.evaluate(([line, v]) => {
    for (const c of __stage.cues.values()) if (c.lyric === line) c.root.style.opacity = v;
  }, [line, v]);
  const shown = await shot();
  await hide('0');
  const bare = await shot();
  await hide('');
  return page.evaluate(async ([a, b, boxes]) => {
    const read = async (src) => {
      const img = new Image();
      img.src = `data:image/png;base64,${src}`;
      await img.decode();
      const g = new OffscreenCanvas(img.width, img.height).getContext('2d');
      g.drawImage(img, 0, 0);
      return g.getImageData(0, 0, img.width, img.height);
    };
    const [p, q] = [await read(a), await read(b)];
    const lum = (d, i) => [0.2126, 0.7152, 0.0722].reduce((s, k, j) => { const v = d[i + j] / 255; return s + k * (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4); }, 0);
    return Math.min(...boxes.map(([x, y, w, h]) => {
      const ratios = []; // the ink of a word is where the two frames differ most
      for (let j = Math.max(0, y | 0); j < Math.min(p.height, y + h); j++) for (let i = Math.max(0, x | 0); i < Math.min(p.width, x + w); i++) {
        const k = (j * p.width + i) * 4;
        const [m, n] = [lum(p.data, k), lum(q.data, k)];
        ratios.push((Math.max(m, n) + 0.05) / (Math.min(m, n) + 0.05));
      }
      ratios.sort((m, n) => n - m);
      return ratios[Math.floor(ratios.length * 0.08)] ?? 1;
    }));
  }, [shown, bare, boxes]);
}
const last = Math.min(Number(to), music.duration - 0.5);
const moments = [];
music.lyrics.forEach((l, i) => {
  moments.push([l.chars[Math.floor(l.chars.length / 2)] + 0.1, `l${i}-mid`], [Math.min(l.chars.at(-1) + 0.25, l.end), `l${i}-sung`]);
  if (i) moments.push([l.t - 0.05, `l${i}-change`]);
});
music.beats.sections.forEach((s, k) => moments.push([s + 0.05, `s${k}-hit`], [s + 3, `s${k}-in`]));
moments.sort((a, b) => a[0] - b[0]);
let first = null;
const contrasts = [];
let [sung, crossings] = [0, 0];
for (const [at, name] of moments) {
  if (at < Number(from) + 1 || at > last) continue;
  const now = await page.evaluate(() => __stage.media.audio?.currentTime ?? 0);
  if (at < now - 0.05) continue;
  await page.waitForFunction((at) => __stage.media.audio.currentTime >= at, at, { polling: 'raf', timeout: 60000 });
  const s = await state();
  first ??= s;
  await page.screenshot({ path: `${out}/${s.t.toFixed(2).padStart(6, '0')}-${name}.jpg`, type: 'jpeg', quality: 80 });
  const n = /^l(\d+)-sung/.exec(name)?.[1];
  const clear = n && await contrast(Number(n));
  if (clear) contrasts.push(clear);
  if (clear && clear < 2.5) console.log(`${s.t.toFixed(2)} line ${n} "${music.lyrics[n].text}": hard to read, contrast ${clear.toFixed(1)}`);
  const here = s.lines.find((l) => String(l.line) === n && !l.leaving);
  if (n && (!here || here.on < here.of || here.faint || here.cut || here.px < 20)) console.log(`${s.t.toFixed(2)} line ${n} "${music.lyrics[n].text}":`, JSON.stringify(here ?? 'not on the screen'));
  if (n && s.other.length) console.log(`${s.t.toFixed(2)} other words beside line ${n}:`, JSON.stringify(s.other));
  if (n) sung += 1;
  if (n && s.crossed.length) (crossings += 1), console.log(`${s.t.toFixed(2)} line ${n} crosses Velody:`, s.crossed.join(' '));
  const old = s.lines.filter((l) => !l.leaving && l.line != null && music.lyrics[l.line].end + 2 < s.t);
  if (old.length) console.log(`${s.t.toFixed(2)} left behind:`, JSON.stringify(old));
}
const end = await state();
console.log(`lines over her body: ${crossings} of ${sung}`);
if (contrasts.length) console.log(`contrast of the weakest word per line: median ${contrasts.sort((a, b) => a - b)[contrasts.length >> 1].toFixed(1)}, worst ${contrasts[0].toFixed(1)} of ${contrasts.length} lines`);
const lit = await page.evaluate(() => Object.values(window.__lit).flat().filter((x) => Number.isFinite(x)));
lit.sort((a, b) => a - b);
console.log(`words lit after being sung: median ${(lit[lit.length >> 1] * 1000).toFixed(0)} ms, worst ${(lit.at(-1) * 1000).toFixed(0)} ms of ${lit.length}; ${((end.frames - first.frames) / (end.t - first.t)).toFixed(0)} fps`);
await browser.close();
