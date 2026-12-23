// What the stage promises a phone: a picture the music moves is painted once, a song never has more painted ornaments on
// the screen than there is room for, and words are never what is left out.
//   node tools/stage/smoothtest.mjs [test ...]     (exit code 1 when one fails; WEB=dir tests another copy of the page)
import { createRequire } from 'module';
import { createServer } from 'http';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const CHROME = '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome';
const WEB = process.env.WEB || path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web');
const wanted = process.argv.slice(2);

const DOT = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M/wHwAEBgIApD5fRAAAAABJRU5ErkJggg==', 'base64');
const server = createServer((q, r) => {
  const name = path.normalize(q.url.split('?')[0]);
  if (name.startsWith('/media/')) return r.setHeader('content-type', 'image/png').end(DOT);
  const at = WEB + (name === '/' ? '/index.html' : name);
  if (!fs.existsSync(at)) return r.writeHead(404).end();
  r.setHeader('content-type', { '.html': 'text/html', '.js': 'text/javascript' }[path.extname(at)] ?? 'application/octet-stream').end(fs.readFileSync(at));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: CHROME, headless: true, args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization'] });

const cue = (xml) => ({ type: 'cue', stream: 's', xml });
const cuts = (n, name) => Array.from({ length: n }, (_, i) => `<figure data-material="cut-${name}${i}.webp" style="position:absolute;margin:0;left:${i * 9}%;top:${i * 12}%;width:${30 - i * 3}%"></figure>`).join('');
const beats = Array.from({ length: 80 }, (_, i) => i * 0.5);
const SONG = { type: 'data', key: 'music', value: { id: 'song', duration: 40, beats: { tempo: 120, beats, downbeatPhase: 0, sections: [0, 20], fps: 10, bass: Array(400).fill(0.8), energy: Array(400).fill(0.8), mid: Array(400).fill(0.5), high: Array(400).fill(0.5), onset: Array(400).fill(0.5) },
  lyrics: [{ t: 1, end: 5, text: 'words that stay' }, { t: 6, end: 10, text: 'and more words' }] } };
const WORLD = cue(`<cue id="world" layer="back" place="full"><div>${cuts(5, 'w')}</div></cue>`);
const LINE = cue('<cue id="l0" layer="text" line="0" split="words" place="0 0.4 1 0.3" at="t:1"><p>words that stay</p></cue>');
const ART = (until) => cue(`<cue id="l0-x" layer="art" place="full" at="t:1" until="t:${until}"><div><figure data-material="pic-a.webp" style="position:absolute;inset:0;margin:0"></figure>${cuts(5, 'a')}</div></cue>`);

/** A page with the given messages, as the app shows it; with a song its player runs from `from` on. */
async function open(messages, { from = 0, w = 475, h = 751 } = {}) {
  const page = await browser.newPage({ viewport: { width: w, height: h }, deviceScaleFactor: 2 });
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e.stack || e).slice(0, 400)));
  await page.goto(`http://127.0.0.1:${server.address().port}/?app=1`);
  await page.waitForFunction(() => window.__stage);
  await page.evaluate(([messages, from]) => {
    __stage.handle({ type: 'moment' });
    const song = messages.some((m) => m.key === 'music');
    const zero = performance.now() - from * 1000;
    window.now = () => (performance.now() - zero) / 1000;
    const tell = () => velody.receive({ type: 'music', id: 'song', position: performance.now() - zero, playing: true });
    if (song) setInterval(tell, 250);
    for (const m of messages) {
      __stage.handle(m);
      if (m.key === 'music') tell();
    }
    window.shown = () => [...document.querySelectorAll('.cue [data-material]')].filter((f) => f.checkVisibility()).map((f) => f.dataset.material);
  }, [messages, from]);
  page.errors = errors;
  return page;
}
const until = (page, t) => page.waitForFunction((t) => now() >= t, t, { polling: 'raf' });

const TESTS = {
  'a picture that the music moves is painted once': async (check) => {
    const page = await open([SONG, cue('<cue id="scene" op="scene" camera="0.8" palette="#111 #222 #333 #444 #555"></cue>'),
      cue(`<cue id="world" layer="back" place="full"><style>.c{position:absolute;inset:-10%;transform:scale(calc(1 + var(--pulse)*.1))}.c i{position:absolute;inset:0;background:repeating-linear-gradient(45deg,#123,#456 40px)}</style><div class="c"><i></i></div></cue>`), LINE]);
    await until(page, 2.5);
    const cdp = await browser.newBrowserCDPSession();
    const events = [];
    cdp.on('Tracing.dataCollected', (e) => events.push(...e.value));
    await cdp.send('Tracing.start', { transferMode: 'ReportEvents', traceConfig: { includedCategories: ['cc'], excludedCategories: ['*'] } });
    const n = await page.evaluate(() => __stage.frames);
    await page.waitForTimeout(1500);
    const frames = (await page.evaluate(() => __stage.frames)) - n;
    const done = new Promise((ok) => cdp.once('Tracing.tracingComplete', ok));
    await cdp.send('Tracing.end');
    await done;
    const painted = events.filter((e) => e.name === 'RasterTask').length / frames;
    page.numbers = `${painted.toFixed(2)} tiles per frame`;
    check(painted < 2, `${painted.toFixed(1)} tiles painted per frame`);
    return page;
  },
  'a song has no more ornaments than there is room for, and its words': async (check) => {
    const page = await open([SONG, WORLD, LINE, ART(4)]);
    await until(page, 0.9);
    const before = (await page.evaluate(() => shown())).length;
    await until(page, 3.2);
    const during = await page.evaluate(() => shown());
    check(during.length <= 7, `${during.length} ornaments at once: ${during}`);
    check(during.includes('pic-a.webp'), 'the picture of the line stays');
    check(await page.evaluate(() => [...document.querySelectorAll('[data-cue="s/l0"] .u')].every((u) => u.checkVisibility({ opacityProperty: true })) && document.querySelectorAll('[data-cue="s/l0"] .u').length === 3), 'every word is there');
    await until(page, 5.6);
    const after = (await page.evaluate(() => shown())).length;
    check(before > 0 && after === before, `the world has its own again when the line has gone: ${before} before, ${after} after`);
    return page;
  },
  'nothing is taken from an answer': async (check) => {
    const page = await open([cue(`<cue id="fruit" layer="info" place="full"><div>${cuts(9, 'f')}</div></cue>`)]);
    await page.waitForTimeout(1500);
    const n = (await page.evaluate(() => shown())).length;
    check(n === 9, `${n} of 9 pictures`);
    return page;
  },
};

let failed = 0;
for (const [name, test] of Object.entries(TESTS)) {
  if (wanted.length && !wanted.some((w) => name.includes(w))) continue;
  const wrong = [];
  const page = await test((ok, what) => ok || wrong.push(what)).catch((e) => wrong.push(String(e)));
  if (page?.errors?.length) wrong.push(...page.errors);
  await page?.close?.();
  if (process.env.NUMBERS) console.log(page.numbers ?? '');
  console.log(wrong.length ? `FAIL ${name}\n     ${wrong.join('\n     ')}` : `ok   ${name}`);
  failed += wrong.length > 0;
}
await browser.close();
server.close();
process.exitCode = failed ? 1 : 0;
