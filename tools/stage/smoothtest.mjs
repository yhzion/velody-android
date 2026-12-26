// What the stage promises a phone: a picture the music moves is painted once, what a slow phone goes without goes in a fixed order, and words are never
// what is left out.
//   node tools/stage/smoothtest.mjs [test ...]     (exit code 1 when one fails; WEB=dir tests another copy of the page)
import { createRequire } from 'module';
import { createServer } from 'http';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
import { CPU, GPU, room } from './room.mjs';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const CHROME = '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome';
const WEB = process.env.WEB || path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web');
const wanted = process.argv.slice(2);

const DOT = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M/wHwAEBgIApD5fRAAAAABJRU5ErkJggg==', 'base64');
const edition = { n: 1 };
const server = createServer((q, r) => {
  const name = path.normalize(q.url.split('?')[0]);
  if (name.startsWith('/media/')) return r.setHeader('content-type', 'image/png').end(DOT);
  const at = WEB + (name === '/' ? '/index.html' : name);
  if (!fs.existsSync(at)) return r.writeHead(404).end();
  r.setHeader('etag', `"${edition.n}"`);
  r.setHeader('content-type', { '.html': 'text/html', '.js': 'text/javascript' }[path.extname(at)] ?? 'application/octet-stream').end(fs.readFileSync(at));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: CHROME, headless: true, args: process.env.ON !== 'cpu' && room() ? GPU : CPU });

const cue = (xml) => ({ type: 'cue', stream: 's', xml });
const cuts = (n, name) => Array.from({ length: n }, (_, i) => `<figure data-material="cut-${name}${i}.webp" style="position:absolute;margin:0;left:${i * 9}%;top:${i * 12}%;width:${30 - i * 3}%"></figure>`).join('');
const beats = Array.from({ length: 80 }, (_, i) => i * 0.5);
const SONG = { type: 'data', key: 'music', value: { id: 'song', duration: 40, beats: { tempo: 120, beats, downbeatPhase: 0, sections: [0, 20], fps: 10, bass: Array(400).fill(0.8), energy: Array(400).fill(0.8), mid: Array(400).fill(0.5), high: Array(400).fill(0.5), onset: Array(400).fill(0.5) },
  lyrics: [{ t: 1, end: 5, text: 'words that stay' }, { t: 6, end: 10, text: 'and more words' }] } };
const WORLD = cue(`<cue id="world" layer="back" place="full"><div>${cuts(5, 'w')}</div></cue>`);
const LINE = cue('<cue id="l0" layer="text" line="0" split="words" place="0 0.4 1 0.3" at="t:1"><p>words that stay</p></cue>');
const ART = (until) => cue(`<cue id="l0-x" layer="art" place="full" at="t:1" until="t:${until}"><div><figure data-material="pic-a.webp" style="position:absolute;inset:0;margin:0"></figure>${cuts(5, 'a')}</div></cue>`);

/** A page with the given messages, as the app shows it; with a song its player runs from `from` on. */
async function open(messages, { step, from = 0, w = 475, h = 751 } = {}) {
  const page = await browser.newPage({ viewport: { width: w, height: h }, deviceScaleFactor: 2 });
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e.stack || e).slice(0, 400)));
  await page.goto(`http://127.0.0.1:${server.address().port}/?app=1`);
  await page.waitForFunction(() => window.__stage);
  await page.waitForTimeout(700); // the graphics are open
  await page.evaluate(([messages, from, step]) => {
    __stage.handle({ type: 'moment' });
    const song = messages.some((m) => m.key === 'music');
    const zero = performance.now() - from * 1000;
    window.now = () => (performance.now() - zero) / 1000;
    const tell = () => velody.receive({ type: 'music', id: 'song', position: performance.now() - zero, playing: true });
    if (song) setInterval(tell, 250);
    for (const m of messages) {
      __stage.handle(m);
      if (m.key === 'music') tell();
      if (m.key === 'music' && step != null && __stage.pace) Object.assign(__stage.pace, { step, frame(ts) { this.drawn = ts; return false; }, rise: () => false }); // held there
    }
    window.shown = () => [...document.querySelectorAll('.cue [data-material]')].filter((f) => f.checkVisibility({ visibilityProperty: true })).map((f) => f.dataset.material);
  }, [messages, from, step]);
  page.errors = errors;
  return page;
}
const until = (page, t) => page.waitForFunction((t) => now() >= t, t, { polling: 'raf' });

/** How many tiles the browser paints for one frame of the page, over `ms`. */
async function tiles(page, ms) {
  const cdp = await browser.newBrowserCDPSession();
  const events = [];
  cdp.on('Tracing.dataCollected', (e) => events.push(...e.value));
  await cdp.send('Tracing.start', { transferMode: 'ReportEvents', traceConfig: { includedCategories: ['cc', 'blink.user_timing'], excludedCategories: ['*'] } });
  await page.waitForTimeout(500); // to begin a trace makes the browser paint everything once
  const n = await page.evaluate(() => { performance.mark('counted'); return __stage.frames; });
  await page.waitForTimeout(ms);
  const frames = (await page.evaluate(() => __stage.frames)) - n;
  const done = new Promise((ok) => cdp.once('Tracing.tracingComplete', ok));
  await cdp.send('Tracing.end');
  await done;
  const { ts } = events.find((e) => e.name === 'counted');
  return events.filter((e) => e.name === 'RasterTask' && e.ts > ts).length / frames;
}

const { MIDDLE, Pace, STEPS } = await import(fs.existsSync(`${WEB}/pace.js`) ? `${WEB}/pace.js` : 'data:text/javascript,export const MIDDLE = 0, STEPS = [], Pace = null');
/** Feeds a pace with ticks of the screen: `gap(t)` ms after each other for `s` seconds. Returns when it changed. */
function run(pace, from, s, gap, quiet = () => true, song = false) {
  const changes = [];
  let t = from;
  while (t < from + s * 1000) {
    t += gap(t);
    if (!pace.due(t, song)) continue;
    const was = pace.step;
    if (pace.frame(t) || (quiet(t) && pace.rise(t))) changes.push([t - from, was, pace.step]);
  }
  return { t, changes };
}

const TESTS = {
  'the frame report counts gaps strictly over 33 ms before rounding': async (check) => {
    const pace = new Pace();
    pace.frame(0);
    const counts = [33, 66.2, 100.2, 135.2].map((ts) => {
      pace.frame(ts);
      return pace.report().over33;
    });
    check(counts.join() === '0,1,2,3', `cumulative counts: ${counts}`);
    check(pace.report().p99 === 35, 'the percentile still uses rounded gaps');
    pace.begin();
    check(pace.report().over33 === 0, 'each song starts at zero');
  },
  'overload takes something away within half a second, a few good seconds give it back': async (check) => {
    const p = new Pace(0);
    let { t, changes } = run(p, 0, 5, () => 16.7);
    check(!changes.length, `nothing changes while all is well: ${changes}`);
    ({ t, changes } = run(p, t, 0.6, () => 33.4));
    check(changes[0]?.[0] <= 500, `the first step after ${changes[0]?.[0]} ms`);
    ({ t } = run(p, t, 1, () => 16.7)); // the last late ones pass by
    const low = p.step;
    ({ t, changes } = run(p, t, 60, () => 16.7));
    check(changes.length === low && changes[0][0] > 3000 && changes[0][0] < 8000 && changes.at(-1)[0] < 60000, `it comes back from ${low}: ${changes.map(([at]) => Math.round(at))}`);
    check(changes.every(([, a, b]) => b === a - 1), 'one step at a time');
    const q = new Pace(0);
    q.to(4);
    ({ changes } = run(q, 0, 60, () => 16.7, () => false));
    check(!changes.length, 'nothing comes back in the middle of a line');
  },
  'a song starts in the middle, whatever came before it': async (check) => {
    const p = new Pace(0);
    let { t } = run(p, 0, 5, () => 60);
    check(p.step === STEPS.length - 1, `a page being opened: ${p.step}`);
    p.start(t);
    check(p.step === MIDDLE, `the song starts at ${p.step}`);
    ({ t } = run(p, t, 40, () => 16.7));
    check(p.step === 0, `and has everything on a phone that keeps up: ${p.step}`);
  },
  'late frames that no effect is to blame for do not keep a song poor': async (check) => {
    // as measured on his phone: 3.7 % late at the lowest step, scattered, now and then one of 100 ms
    const random = ((s) => () => ((s = (s * 16807) % 2147483647) / 2147483647))(7);
    const p = new Pace(0);
    p.start(0);
    run(p, 0, 170, () => { const r = random(); return r < 0.004 ? 100 : r < 0.037 ? 33.4 : 16.7; });
    const { at } = p.report();
    check(at[0] + at[1] + at[2] > 70, `time at each step: ${at}`);
    const q = new Pace(0); // even when there are many: taking away does not help, so it is given back
    q.start(0);
    run(q, 0, 170, () => (random() < 0.09 ? 33.4 : 16.7));
    check(q.report().at.slice(0, 4).reduce((a, b) => a + b) > 70, `with 9 %: ${q.report().at}`);
  },
  'a phone that cannot carry a step stays below it': async (check) => {
    const p = new Pace(0);
    p.start(0);
    run(p, 0, 170, () => (p.step < 2 ? 33.4 : 16.7)); // the two richest are too much for it
    const { at, late, frames } = p.report();
    check(late / frames < 0.02, `${late} of ${frames} late: it does not keep trying`);
    check(at[2] > 60, `time at each step: ${at}`);
    for (const bad of [2, 5]) { // scattered, but only with the richer steps
      const random = ((s) => () => ((s = (s * 16807) % 2147483647) / 2147483647))(11);
      const s = new Pace(0);
      s.start(0);
      run(s, 0, 170, () => (random() < (s.step < bad ? 0.15 : 0.01) ? 33.4 : 16.7));
      check(s.report().at.slice(bad).reduce((a, b) => a + b) > 60, `15 % late below ${bad}: ${s.report().at}`);
    }
    const slow = new Pace(0);
    slow.start(0);
    run(slow, 0, 60, () => 33.4);
    check(slow.report().at[STEPS.length - 1] > 70, `always 30 frames a second is late, not the pace of the screen: ${slow.report().at}`);
    const hot = new Pace(0);
    hot.warm(3);
    run(hot, 0, 100, () => 16.7);
    check(hot.step === MIDDLE, `a hot phone does without the richest steps: ${hot.step}`);
    hot.warm(5);
    check(hot.step === 5, `a very hot one without nearly all: ${hot.step}`);
  },
  'no more than 60 frames a second': async (check) => {
    for (const hz of [60, 80, 90, 120]) {
      const p = new Pace(0);
      run(p, 0, 3, () => 1000 / hz);
      p.begin();
      run(p, 3000, 3, () => 1000 / hz);
      const { frames, late } = p.count;
      check(late === 0, `${hz} Hz: ${late} late`);
      check(hz === 120 ? Math.abs(frames - 180) < 5 : frames <= hz * 3 + 2, `${hz} Hz: ${frames / 3} frames a second`);
    }
  },
  'a phone is spared before it is hot, and has all again when it is cool': async (check) => {
    const p = new Pace(0);
    let t = 0;
    const seen = [0, 1, 2, 3, 4, 2, 0].map((status) => {
      p.warm(status);
      ({ t } = run(p, t, 60, () => 16.7)); // it keeps up, so only the warmth holds it back
      return p.step;
    });
    check(`${seen}` === `${[0, 1, 2, MIDDLE, MIDDLE, 2, 0]}`, `the step at each warmth: ${seen}`);
  },
  'a song on a hot phone has 30 even frames a second, until it is much cooler': async (check) => {
    for (const hz of [60, 90, 120]) {
      const p = new Pace(0);
      let { t } = run(p, 0, 3, () => 1000 / hz, undefined, true);
      const seen = [[3, true], [2, true], [3, false], [3, true], [1, true], [4, true], [0, true]].map(([status, song]) => {
        p.warm(status);
        ({ t } = run(p, t, 1, () => 1000 / hz, undefined, song)); // it goes over
        p.begin();
        ({ t } = run(p, t, 4, () => 1000 / hz, undefined, song));
        const { frames, late, slow, gaps } = p.count;
        check(late === 0 && gaps.filter(Boolean).length <= 2, `${hz} Hz, warmth ${status}: ${late} late, uneven gaps of ${[...gaps.keys()].filter((k) => gaps[k])} ms`);
        check(slow === (frames < 160 ? frames : 0), `${slow} of ${frames} frames counted as slow`);
        return Math.round(frames / 4);
      });
      const full = hz === 90 ? 90 : 60;
      check(seen.every((n, i) => Math.abs(n - [30, 30, full, 30, full, 30, full][i]) <= 1), `${hz} Hz, frames a second: ${seen}`); // hot, cooling, an answer, a song, cool, very hot, cold
    }
    const p = new Pace(0); // a phone that cannot carry even this goes on taking away
    p.warm(3);
    run(p, 0, 30, () => 1000 / 60 * (p.step < 5 && Math.floor(p.count.frames / 3) % 2 ? 5 : 1), undefined, true);
    check(p.step >= 5, `it stays at ${p.step}`);
  },
  'what goes first': async (check) => {
    const first = (test) => STEPS.findIndex(test);
    const order = [first((s) => s.points < 1), first((s) => s.motes < 1), first((s) => !s.glow), first((s) => !s.mirror), first((s) => s.fine < STEPS[0].fine), first((s) => s.rate > 1)];
    check(order.every((v, i) => v > 0 && (!i || v > order[i - 1])), `points, motes, glow, mirrors, her fine body, her frames: ${order}`);
  },
  'a song is never held up to look behind its words': async (check) => {
    const page = await open([SONG, WORLD, LINE, ART(4)]);
    await page.evaluate(() => {
      window.looks = 0;
      const write = XMLSerializer.prototype.serializeToString;
      XMLSerializer.prototype.serializeToString = function (n) { looks++; return write.call(this, n); };
    });
    await until(page, 3.5);
    check((await page.evaluate(() => looks)) === 0, `${await page.evaluate(() => looks)} looks at the whole screen`);
    check(await page.evaluate(() => getComputedStyle(document.querySelector('[data-cue="s/l0"] .u')).textShadow !== 'none'), 'the words have their ground around them');
    return page;
  },
  'a picture that the music moves is painted once': async (check) => {
    const page = await open([SONG, cue('<cue id="scene" op="scene" camera="0.8" palette="#111 #222 #333 #444 #555"></cue>'),
      cue(`<cue id="world" layer="back" place="full"><style>.c{position:absolute;inset:-10%;transform:scale(calc(1 + var(--pulse)*.1))}.c i{position:absolute;inset:0;background:repeating-linear-gradient(45deg,#123,#456 40px)}</style><div class="c"><i></i></div></cue>`), LINE]);
    await until(page, 2.5);
    const painted = await tiles(page, 1500);
    page.numbers = `${painted.toFixed(2)} tiles per frame`;
    check(painted < 2, `${painted.toFixed(1)} tiles painted per frame`);
    return page;
  },
  'a sung line, its shade and a section of the song do not make the page paint itself anew': async (check) => {
    const shade = (y, at, end) => cue(`<cue id="shade" layer="art" place="0 ${y} 1 0.713" at="t:${at}" until="t:${end}"><svg viewBox="0 0 100 100" preserveAspectRatio="none"><defs><linearGradient id="g" x2="0" y2="1"><stop offset="0" stop-opacity="0"/><stop offset="1" stop-opacity=".6"/></linearGradient></defs><rect width="100" height="100" fill="url(#g)"/></svg></cue>`);
    const page = await open([{ ...SONG, value: { ...SONG.value, beats: { ...SONG.value.beats, sections: [0, 3] } } }, cue('<cue id="scene" op="scene" camera="0.8" palette="#111 #222 #333 #444 #555"><style>.v1{scale:calc(1 + var(--pulse)*.02)}</style></cue>'),
      cue('<cue id="world" layer="back" place="0 0.013 1 0.871"><svg viewBox="0 0 100 100"><defs><radialGradient id="r"><stop stop-color="#fa0"/><stop offset="1" stop-color="#024"/></radialGradient></defs><rect width="100" height="100" fill="url(#r)"/></svg></cue>'),
      shade(0.011, 0.5, 3.3), shade(0.247, 3.3, 9), cue('<cue id="l0-x" layer="art" place="0.2 0.2 0.5 0.5" at="t:1" until="t:9"><div style="width:9em;height:9em;background:#fa0"></div></cue>'), cue('<cue id="l0" layer="text" line="0" split="words" place="0 0.4 1 0.3" at="t:1" until="t:9"><p class="v1">words that stay</p></cue>')]);
    await until(page, 2);
    await page.evaluate(() => { window.first = document.querySelector('[data-cue="s/shade"]'); });
    const painted = await tiles(page, 2500); // the section begins, and the shade goes elsewhere
    page.numbers = `${painted.toFixed(2)} tiles per frame`;
    check(painted < 0.5, `${painted.toFixed(2)} tiles painted per frame`);
    const [same, y, want] = await page.evaluate(() => [first === document.querySelector('[data-cue="s/shade"]') && first.isConnected, first.getBoundingClientRect().top, __stage.V.safe.y + 0.247 * __stage.V.safe.h]);
    check(same, 'the shade is still the same thing');
    check(await page.evaluate(() => !first.nextElementSibling), 'and lies over the picture that came before it moved');
    check(Math.abs(y - want) < 12, `and stands where the new one was to be: ${y.toFixed(0)}, not ${want.toFixed(0)}`); // the camera may be moving it
    return page;
  },
  'a line that comes late is set before its time, with the words lit that are sung already': async (check) => {
    const page = await open([SONG, cue('<cue id="l0" layer="text" line="0" split="words" place="0 0.4 1 0.3" at="t:4" until="t:5.5"><p>words that stay</p></cue>'), cue('<cue id="old" layer="art" place="full" at="t:0.1" until="t:0.2"><figure data-material="pic-old.webp"></figure></cue>')], { from: 2.5 });
    await until(page, 3.6);
    const ahead = await page.evaluate(() => [...document.querySelectorAll('[data-cue="s/l0"]')].map((c) => getComputedStyle(c).visibility));
    check(JSON.stringify(ahead) === '["hidden"]', `set out of sight, once: ${JSON.stringify(ahead)}`);
    check(await page.evaluate(() => !performance.getEntriesByType('resource').some((r) => r.name.includes('pic-old'))), 'what comes after its time does not even load its picture');
    await until(page, 4.5);
    const then = await page.evaluate(() => ({ at: now(), clock: __stage.sig.t, cues: [...document.querySelectorAll('[data-cue="s/l0"]')].map((c) => [getComputedStyle(c).visibility, c.querySelectorAll('.on').length, c.className]), waiting: __stage.queue.map((q) => q.id), gaps: __stage.pace.report().worst.map((w) => w[0]) }));
    check(then.cues.length === 1 && then.cues[0][0] === 'visible' && then.cues[0][1] === 3, `there and lit on its moment: ${JSON.stringify(then)}`);
    await until(page, 6.3);
    check(await page.evaluate(() => !document.querySelector('[data-cue="s/l0"]')), 'and gone after it');
    return page;
  },
  'a page makes room for a newer one when no song plays': async (check) => {
    const page = await browser.newPage();
    const links = [];
    await page.routeWebSocket(/\/ws/, (ws) => { links.push(ws); });
    const load = async () => { await page.goto(`http://127.0.0.1:${server.address().port}/?app=1`); await page.waitForTimeout(1500); await page.evaluate(() => { window.old = true; }); };
    const isOld = () => page.evaluate(() => !!window.old);
    await load();
    links.at(-1).close();
    await page.waitForTimeout(5000);
    check(await isOld(), 'the same edition stays');
    edition.n = 2;
    await page.evaluate(() => { __stage.handle({ type: 'data', key: 'music', value: { id: 'song', duration: 9 } }); window.told = setInterval(() => velody.receive({ type: 'music', id: 'song', position: performance.now(), playing: true }), 200); });
    links.at(-1).close();
    await page.waitForTimeout(5000);
    check(await isOld(), 'not while a song plays');
    await page.evaluate(() => { clearInterval(told); velody.receive({ type: 'music', id: 'song', position: 9000, playing: false });
      __stage.handle({ type: 'moment' });
      __stage.handle({ type: 'cue', stream: 'q', xml: '<cue id="lead" layer="text" place="0 0 1 0.3">an answer</cue>' }); });
    await page.waitForTimeout(5000);
    check(await isOld(), 'not while an answer is there to be read');
    await page.evaluate(() => __stage.handle({ type: 'clear' }));
    await page.waitForTimeout(5000);
    check(!(await isOld()), 'the new one comes when it is quiet');
    return page;
  },
  'a question keeps the lines it was written in': async (check) => {
    const page = await open([]);
    const tall = await page.evaluate(() => {
      const heights = ['one two three', 'one\ntwo\nthree'].map((text, n) => {
        velody.receive({ type: 'question', id: `q${n}`, text, buttons: [{ label: 'yes', answer: 'yes' }] });
        const height = document.querySelector('#question p').getBoundingClientRect().height;
        velody.receive({ type: 'question', id: `q${n}`, done: true });
        return height;
      });
      return heights[1] / heights[0];
    });
    check(tall > 2.5, `three lines are ${tall} times as high as one`);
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
