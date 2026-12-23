// How heavy the stage is for a phone: plays a recording as the app would, with the tile memory a phone's web view has, and
// counts what the compositor has to carry: layers, their memory, tiles that found no room (they flicker), frame times, and
// what painting Velody costs.
//   node tools/stage/smooth.mjs <recording.jsonl> [--web dir] [--size 821x1088@2.25] [--from s] [--for s] [--slow n]
//        [--shots dir] [--at s,s,...] [--gl gl-egl|swiftshader] [--query extra] [--limit MB] [--worst n] [--cpu] [--json]
//        [--surfaces] counts what the web view of the phone has to make anew while it draws, on the same graphics path (Vulkan): the images Skia
//                     needs beside the tiles (blurs, masks, groups), the tiles that are painted, the passes, and names the peaks
//        [--who]      with it: which things on the page are painted again and again
import { execFileSync } from 'child_process';
import { createRequire } from 'module';
import { createServer } from 'http';
import fs from 'fs';
import os from 'os';
import path from 'path';
import { fileURLToPath } from 'url';
import { room } from './room.mjs';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const CHROME = '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome';
const DATA = process.env.CUE_DATA || `${os.homedir()}/.local/share/velody/stage`;

const args = process.argv.slice(2);
const option = (name, or) => {
  const i = args.indexOf(`--${name}`);
  return i < 0 ? or : args.splice(i, 2)[1];
};
const WEB = option('web', path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web'));
const [, W, H, DPR] = /^(\d+)x(\d+)@([\d.]+)$/.exec(option('size', '821x1088@2.25')).map(Number);
const FROM = Number(option('from', 24));
const FOR = Number(option('for', 8));
const SLOW = Number(option('slow', 0));
const SHOTS = option('shots', '');
const AT = option('at', '').split(',').filter(Boolean).map(Number);
const GL = option('gl', 'gl-egl');
const QUERY = option('query', '');
const WORST = Number(option('worst', 0)); // how many of the longest frames to tell about, with what happened in them
const CPU = args.includes('--cpu') && args.splice(args.indexOf('--cpu'), 1).length > 0; // processor time of the main thread per task: says the same on a busy machine
const flag = (name) => args.includes(`--${name}`) && args.splice(args.indexOf(`--${name}`), 1).length > 0;
const SURFACES = flag('surfaces');
const WHO = flag('who');
const TRACED = !WORST;
const JSON_ONLY = args.includes('--json') && args.splice(args.indexOf('--json'), 1).length > 0;
const file = fs.existsSync(args[0]) ? args[0] : `${DATA}/recordings/${args[0]}`;
const rows = fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));

const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.webp': 'image/webp', '.png': 'image/png', '.jpg': 'image/jpeg', '.svg': 'image/svg+xml', '.woff2': 'font/woff2' };
const server = createServer((q, r) => {
  const name = path.normalize(decodeURIComponent(q.url.split('?')[0]));
  const at = name === '/' ? `${WEB}/index.html` : name.startsWith('/fonts/') ? DATA + name : name.startsWith('/media/') ? DATA + name.slice(6) : WEB + name;
  if (!fs.existsSync(at)) return r.writeHead(404).end();
  r.setHeader('content-type', TYPES[path.extname(at)] ?? 'application/octet-stream');
  r.end(fs.readFileSync(at));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));

// Android gives a web view 20 screens of tiles (android_webview: kMemoryMultiplier), in steps of 5 MB.
const LIMIT = Number(option('limit', Math.ceil((W * DPR * H * DPR * 4 * 20) / 5e6) * 5));
if (GL === 'gl-egl' && !room()) {
  console.log('Less than 7 GB are free on GPU 0: the live services need them. Nothing was measured.');
  process.exit(2);
}
const made = `${os.tmpdir()}/surfaces-${process.pid}`; // the layer, and what it writes down
if (SURFACES) {
  fs.mkdirSync(made);
  execFileSync('gcc', ['-shared', '-fPIC', '-O2', '-o', `${made}/layer.so`, path.join(path.dirname(fileURLToPath(import.meta.url)), 'surfaces.c')]);
  fs.writeFileSync(`${made}/layer.json`, JSON.stringify({ file_format_version: '1.0.0', layer: { name: 'VK_LAYER_surfaces', type: 'GLOBAL', library_path: './layer.so', api_version: '1.3.0', implementation_version: '1', description: 'surfaces' } }));
}
const browser = await chromium.launch({ executablePath: CHROME, headless: true,
  env: SURFACES ? { ...process.env, VK_INSTANCE_LAYERS: 'VK_LAYER_surfaces', VK_LAYER_PATH: made, SURFACES: `${made}/list` } : process.env,
  args: [...(SURFACES ? ['--no-sandbox', '--use-angle=vulkan'] : [`--use-angle=${GL}`]), '--ignore-gpu-blocklist', '--enable-gpu-rasterization', '--enable-unsafe-swiftshader', `--force-gpu-mem-available-mb=${LIMIT}`] });
const page = await browser.newPage({ viewport: { width: W, height: H }, deviceScaleFactor: DPR });
page.on('pageerror', (e) => console.log('PAGE ERROR', String(e.stack || e).slice(0, 400)));
await page.addInitScript(() => {
  window.__gl = { ns: 0, n: 0, px: 0 };
  window.__work = []; // what the page itself needs for a frame: unlike the gaps it does not depend on who else uses this machine
  const ask = requestAnimationFrame;
  window.requestAnimationFrame = (f) => ask((ts) => {
    const at = performance.now();
    f(ts);
    window.__work.push(performance.now() - at);
  });
  const get = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = function (kind, ...rest) { // the time the graphics card spends on Velody
    const gl = get.call(this, kind, ...rest);
    if (kind !== 'webgl2' || !gl || gl.timed) return gl;
    gl.timed = true;
    const ext = gl.getExtension('EXT_disjoint_timer_query_webgl2');
    const waiting = [];
    const draw = gl.drawArrays.bind(gl);
    gl.drawArrays = (...a) => {
      while (waiting.length && gl.getQueryParameter(waiting[0], gl.QUERY_RESULT_AVAILABLE)) {
        const q = waiting.shift();
        window.__gl.ns += gl.getQueryParameter(q, gl.QUERY_RESULT);
        gl.deleteQuery(q);
      }
      window.__gl.n++;
      window.__gl.px += this.width * this.height;
      if (!ext) return draw(...a);
      const q = gl.createQuery();
      gl.beginQuery(ext.TIME_ELAPSED_EXT, q);
      draw(...a);
      gl.endQuery(ext.TIME_ELAPSED_EXT);
      waiting.push(q);
    };
    return gl;
  };
});
if (WORST) await page.addInitScript(() => {
  window.__long = [];
  new PerformanceObserver((l) => { for (const e of l.getEntries()) window.__long.push({ at: (window.player?.now() ?? 0) - (performance.now() - e.startTime) / 1000, ms: e.duration, render: e.renderStart && e.startTime + e.duration - e.renderStart, style: e.styleAndLayoutStart && e.startTime + e.duration - e.styleAndLayoutStart,
    scripts: e.scripts.map((q) => `${q.sourceFunctionName || q.invoker}@${q.sourceURL.split('/').pop()}:${q.sourceCharPosition} ${q.duration.toFixed(0)}${q.forcedStyleAndLayoutDuration > 1 ? ` (layout ${q.forcedStyleAndLayoutDuration.toFixed(0)})` : ''}`) }); }).observe({ type: 'long-animation-frame', buffered: false });
});
await page.goto(`http://127.0.0.1:${server.address().port}/?app=1${QUERY && `&${QUERY}`}`);
await page.waitForFunction(() => window.__stage);
await page.waitForTimeout(1200);
const cdp = await page.context().newCDPSession(page);
if (SLOW) await cdp.send('Emulation.setCPUThrottlingRate', { rate: SLOW });

const song = rows.find((m) => m.type === 'data' && m.key === 'music');
if (song) song.value.id ??= 'song';
await page.evaluate(([rows, from, id]) => {
  const player = (window.player = { zero: performance.now() - from * 1000, now: () => (performance.now() - player.zero) / 1000 });
  const left = rows.filter((m) => m.type !== 'play');
  const feed = () => { // everything arrives when it arrived then
    while (left.length && left[0].dt <= player.now()) __stage.handle(left.shift());
  };
  if (id) {
    const tell = () => velody.receive({ type: 'music', id, position: player.now() * 1000, playing: true });
    feed();
    tell();
    setInterval(tell, 250);
  }
  feed();
  setInterval(feed, 30);
}, [rows, FROM, song?.value.id]);
await page.waitForTimeout(1500);

// ---- layers, as the inspector lists them
let layers = [];
const most = { layers: 0, MB: 0, list: [] };
cdp.on('LayerTree.layerTreeDidChange', (e) => {
  if (!e.layers) return;
  layers = e.layers.filter((l) => l.drawsContent && !l.invisible);
  const MB = layers.reduce((s, l) => s + (l.width * l.height * 4 * DPR * DPR) / 1e6, 0);
  most.layers = Math.max(most.layers, layers.length);
  if (MB > most.MB) Object.assign(most, { MB, list: layers.map((l) => [l.width, l.height, l.backendNodeId]) });
});
if (TRACED && !CPU && !SURFACES) await cdp.send('LayerTree.enable');
const owners = new Map(); // layer -> what it shows
if (WHO) {
  await cdp.send('DOM.enable');
  await cdp.send('LayerTree.enable');
  cdp.on('LayerTree.layerTreeDidChange', async (e) => {
    for (const l of e.layers ?? []) if (!owners.has(l.layerId)) {
      owners.set(l.layerId, `layer ${l.layerId}`);
      const { object } = await cdp.send('DOM.resolveNode', { backendNodeId: l.backendNodeId }).catch(() => ({}));
      if (!object) continue;
      const { result } = await cdp.send('Runtime.callFunctionOn', { objectId: object.objectId, returnByValue: true, functionDeclaration: `function () { const e = this.nodeType === 1 ? this : this.parentElement;
        if (!e) return 'page';
        return (e.closest('.cue')?.dataset.cue ?? '') + ' <' + e.localName + (e.id ? '#' + e.id : '') + (e.className && e.className.baseVal === undefined ? '.' + String(e.className).trim().replace(/\\s+/g, '.') : '') + '>' + (e.dataset?.layer ?? ''); }` }).catch(() => ({}));
      if (result?.value) owners.set(l.layerId, `${result.value} ${l.width}x${l.height}`);
    }
  });
}

const bcdp = await browser.newBrowserCDPSession();
const events = [];
bcdp.on('Tracing.dataCollected', (e) => events.push(...e.value));
if (TRACED) await bcdp.send('Tracing.start', { transferMode: 'ReportEvents', traceConfig: { recordMode: 'recordAsMuchAsPossible', includedCategories: SURFACES ? ['cc', 'viz', 'gpu', 'toplevel', 'blink.user_timing', 'devtools.timeline'] : CPU ? ['toplevel', 'devtools.timeline'] : ['cc', 'viz', 'disabled-by-default-memory-infra'], excludedCategories: ['*'], memoryDumpConfig: { triggers: [] } } });
if (SURFACES) await page.waitForTimeout(700); // to begin a trace makes the browser paint everything once
const began = await page.evaluate(() => {
  Object.assign(window.__gl, { ns: 0, n: 0, px: 0 });
  window.__gaps = [];
  let last = performance.now();
  const look = (t) => {
    window.__gaps.push(t - last);
    last = t;
    window.__look = requestAnimationFrame(look);
  };
  window.__look = requestAnimationFrame((t) => { last = t; look(t); });
  __stage.pace?.begin();
  window.__long = [];
  window.__work = [];
  window.__f0 = __stage.frames;
  performance.mark('measured');
  return player.now();
});
const t0 = Date.now();
if (SHOTS) fs.mkdirSync(SHOTS, { recursive: true });
for (const at of AT) {
  await page.waitForFunction((at) => player.now() >= at, at, { polling: 'raf' });
  await page.screenshot({ path: `${SHOTS}/${String(at).padStart(5, '0')}.jpg`, type: 'jpeg', quality: 85 });
}
await page.waitForTimeout(Math.max(0, FOR * 1000 - (Date.now() - t0)));
const inside = await page.evaluate(() => ({ long: window.__long ?? [], work: window.__work, gaps: window.__gaps.slice(2), gl: window.__gl, frames: __stage.frames - window.__f0, dom: document.querySelectorAll('.cue').length,
  budget: __stage.pace?.report() ?? null, cues: [...__stage.cues.values()].map((c) => `${c.key}${c.leaving != null ? ' leaving' : ''}`) }));
const secs = (Date.now() - t0) / 1000;
let canvas = 0;
const tiles = []; // what the tiles really take: a layer that is drawn larger is also painted larger
for (let i = 0; i < (TRACED && !CPU && !SURFACES ? 4 : 0); i++) {
  await bcdp.send('Tracing.requestMemoryDump', { deterministic: false, levelOfDetail: 'detailed' }).catch(() => {});
  await page.waitForTimeout(300);
}
const done = new Promise((ok) => bcdp.once('Tracing.tracingComplete', ok));
if (TRACED) {
  await bcdp.send('Tracing.end');
  await done;
}
await browser.close();
server.close();
if (SURFACES) {
  surfaces(fs.readFileSync(`${made}/list`, 'utf8').split('\n').filter(Boolean).map((l) => l.split(' ').map(Number)));
  fs.rmSync(made, { recursive: true });
  process.exit(0);
}
if (process.env.TRACE) fs.writeFileSync(process.env.TRACE, JSON.stringify(events));

for (const e of events) if (e.ph === 'v' && e.args?.dumps?.allocators) {
  const of = (test) => Object.entries(e.args.dumps.allocators).filter(([k]) => test.test(k)).reduce((s, [, v]) => s + parseInt(v.attrs?.size?.value ?? '0', 16), 0) / 1e6;
  tiles.push(of(/^cc\/tile_memory\/provider_[^/]+$/));
  canvas = Math.max(canvas, of(/^webgl\/[^/]+\/drawing_buffer$/));
}
const at = (list, p) => [...list].sort((a, b) => a - b)[Math.min(list.length - 1, Math.floor(list.length * p))] ?? 0;
const spent = (test) => events.filter((e) => e.ph === 'X' && test(e)).reduce((s, e) => s + e.dur / 1000, 0);
const count = (name) => events.filter((e) => e.name === name && e.ph !== 'E' && e.ph !== 'e').length;
const out = {
  size: `${W}x${H}@${DPR}`, limitMB: LIMIT, seconds: +secs.toFixed(1), cues: inside.cues,
  layers: most.layers, layerMB: Math.round(most.MB), screens: +(most.MB / ((W * H * DPR * DPR * 4) / 1e6)).toFixed(1),
  tileMB: Math.round(Math.max(0, ...tiles)), canvasMB: Math.round(canvas), renderPasses: +(count('DirectRenderer::DrawRenderPass') / Math.max(1, count('DirectRenderer::DrawFrame'))).toFixed(1),
  noRoomPerSecond: +(events.filter((e) => e.name === 'DidPrepareTiles' && e.args.state?.did_oom_on_last_assign).length / secs).toFixed(1),
  fps: +(inside.frames / secs).toFixed(1), p50: +at(inside.gaps, 0.5).toFixed(1), p90: +at(inside.gaps, 0.9).toFixed(1), p99: +at(inside.gaps, 0.99).toFixed(1), worst: +Math.max(...inside.gaps).toFixed(0), over33: inside.gaps.filter((g) => g > 34).length, frames: inside.frames,
  workP99: +at(inside.work, 0.99).toFixed(1), workMax: +Math.max(...inside.work).toFixed(0), workOver16: inside.work.filter((w) => w > 16).length,
  mainMsPerFrame: +(spent((e) => e.name === 'ProxyMain::BeginMainFrame') / Math.max(1, inside.frames)).toFixed(2),
  rasterPerFrame: +(count('RasterTask') / Math.max(1, inside.frames)).toFixed(2),
  drawMsPerFrame: +(spent((e) => e.name === 'Display::DrawAndSwap') / Math.max(1, inside.frames)).toFixed(2),
  glMsPerFrame: +(inside.gl.ns / 1e6 / Math.max(1, inside.frames)).toFixed(3), glMpx: +(inside.gl.px / 1e6 / Math.max(1, inside.gl.n)).toFixed(2), glDraws: inside.gl.n,
  budget: inside.budget,
};
if (CPU) {
  const main = events.find((e) => e.name === 'FireAnimationFrame');
  const here = events.filter((e) => e.pid === main.pid && e.tid === main.tid);
  const tasks = here.filter((e) => e.name === 'ThreadControllerImpl::RunTask' && e.tdur > 0);
  const notes = here.filter((e) => e.name === 'TimeStamp');
  const parts = here.filter((e) => e.ph === 'X' && /^(UpdateLayoutTree|Layout|PrePaint|Paint|Layerize|Commit|FunctionCall|ParseHTML|MinorGC|MajorGC|Decode Image|TimerFire|HitTest|EvaluateScript)$/.test(e.name));
  const t1 = Math.min(...tasks.map((e) => e.ts));
  const ms = tasks.map((e) => e.tdur / 1000);
  console.log(`processor time of the main thread: ${(ms.reduce((a, b) => a + b, 0) / inside.frames).toFixed(2)} ms a frame; tasks over 4 ms ${ms.filter((v) => v > 4).length}, over 8 ms ${ms.filter((v) => v > 8).length}, over 16 ms ${ms.filter((v) => v > 16).length}, longest ${Math.max(...ms).toFixed(0)} ms`);
  for (const e of tasks.sort((a, b) => b.tdur - a.tdur).slice(0, Number(process.env.TOP ?? 20))) {
    const within = (q) => q.ts >= e.ts && q.ts < e.ts + e.dur;
    const sums = {};
    for (const q of parts.filter(within)) sums[q.name] = (sums[q.name] ?? 0) + (q.tdur ?? 0) / 1000;
    console.log(`${(FROM + 1.5 + (e.ts - t1) / 1e6).toFixed(1).padStart(6)} s ${(e.tdur / 1000).toFixed(1).padStart(6)} ms  ${notes.filter(within).map((n) => n.args.data.message).join(', ')}  [${Object.entries(sums).filter(([, v]) => v > 0.5).map(([k, v]) => `${k} ${v.toFixed(1)}`).join(', ')}]`);
  }
}
console.log(JSON.stringify(out, null, JSON_ONLY ? 0 : 1));
for (const f of inside.long.sort((a, b) => b.ms - a.ms).slice(0, WORST)) console.log(`${f.at.toFixed(1)} s  ${f.ms.toFixed(0)} ms  (style, layout, paint ${f.style?.toFixed(0)})  ${f.scripts.join(' | ')}`);
if (process.env.LAYERS) for (const [w, h] of most.list.sort((a, b) => b[0] * b[1] - a[0] * a[1]).slice(0, 40)) console.log(w, h);

/** What was made anew: images as [microseconds, format, width, height, samples], and the tiles of the trace. */
function surfaces(images) {
  const mark = events.find((e) => e.name === 'measured').ts;
  const at = (us) => began + (us - mark) / 1e6;
  const inTime = (t) => t >= began && t < began + secs;
  const list = images.map(([us, format, w, h, samples]) => ({ t: at(us), format, w, h, samples })).filter((i) => inTime(i.t));
  const tiles = events.filter((e) => e.name === 'RasterTask' && e.ph !== 'E' && inTime(at(e.ts)));
  const notes = events.filter((e) => e.name === 'TimeStamp').map((e) => [at(e.ts), e.args.data.message]);
  // The thread that paints and draws for the whole page; in the app's web view the app's own drawing waits for it.
  const card = events.find((e) => e.name.startsWith('RasterDecoderImpl::'));
  const work = events.filter((e) => e.name === 'ThreadControllerImpl::RunTask' && e.pid === card?.pid && e.tid === card.tid && e.tdur > 0 && inTime(at(e.ts)));
  const passes = events.filter((e) => e.name === 'DirectRenderer::DrawRenderPass' && e.ph !== 'E').length / Math.max(1, events.filter((e) => e.name === 'DirectRenderer::DrawFrame' && e.ph !== 'E').length);
  const bytes = (i) => i.w * i.h * i.samples * (i.format === 9 || i.format === 127 ? 1 : 4);
  const bins = Array.from({ length: Math.ceil(secs * 10) }, (_, k) => ({ t: began + k / 10, images: 0, MB: 0, tiles: 0, ms: 0, sizes: new Map() }));
  const bin = (t) => bins[Math.min(bins.length - 1, Math.floor((t - began) * 10))];
  for (const i of list) {
    bin(i.t).images++;
    const size = `${i.w}x${i.h}${i.samples > 1 ? `x${i.samples}` : ''}:${i.format}`;
    bin(i.t).sizes.set(size, (bin(i.t).sizes.get(size) ?? 0) + 1);
    bin(i.t).MB += bytes(i) / 1e6;
  }
  for (const e of tiles) bin(at(e.ts)).tiles++;
  const frames = new Map(); // its work in every sixtieth of a second: what is more than one can hold makes a frame late
  for (const e of work) {
    bin(at(e.ts)).ms += e.tdur / 1000;
    const k = Math.floor(at(e.ts) * 60);
    frames.set(k, (frames.get(k) ?? 0) + e.tdur / 1000);
  }
  const busiest = [...frames].sort((a, b) => b[1] - a[1]);
  const top = [...bins].sort((a, b) => b.images - a.images || b.tiles - a.tiles);
  const round = (v) => +v.toFixed(1);
  const gaps = inside.gaps;
  const out = { from: round(began), seconds: round(secs), imagesPerSecond: round(list.length / secs), imageMBPerSecond: round(list.reduce((s, i) => s + bytes(i), 0) / 1e6 / secs), most: top[0].images, tenthsOver10: bins.filter((b) => b.images > 10).length,
    tilesPerSecond: round(tiles.length / secs), tilesMost: Math.max(...bins.map((b) => b.tiles)), passes: round(passes), cardMsPerSecond: round(work.reduce((s, e) => s + e.tdur, 0) / 1000 / secs), cardMost: round(Math.max(...bins.map((b) => b.ms))), cardFrame: busiest.slice(0, 5).map(([k, ms]) => `${round(ms)}@${round(k / 60)}`).join(' '), framesOver5: busiest.filter(([, ms]) => ms > 5).length, over33: gaps.filter((g) => g > 34).length, worst: Math.round(Math.max(...gaps)), step: inside.budget?.mostly };
  console.log(JSON.stringify(out));
  if (process.env.BINS) fs.writeFileSync(process.env.BINS, JSON.stringify(bins));
  if (JSON_ONLY) return;
  for (const b of top.slice(0, 12)) console.log(`${b.t.toFixed(1).padStart(6)} s  ${String(b.images).padStart(3)} images ${b.MB.toFixed(1).padStart(5)} MB  ${String(b.tiles).padStart(3)} tiles ${b.ms.toFixed(1).padStart(5)} ms  ${[...b.sizes].sort((x, y) => parseInt(y[0], 10) * y[1] - parseInt(x[0], 10) * x[1]).slice(0, 5).map(([size, n]) => `${n} of ${size}`).join(', ')}  ${notes.filter(([t]) => t > b.t - 0.12 && t < b.t + 0.1).map((n) => n[1]).filter((m) => / (set|add|remove|patch) /.test(m)).join(', ')}`);
  if (!WHO) return;
  const reasons = {}; // why there are passes
  for (const e of events) if (e.name === 'RenderSurfaceReasonCount') for (const [k, n] of Object.entries(e.args)) if (typeof n === 'number' && n) reasons[k] = (reasons[k] ?? 0) + n;
  const when = {};
  for (const e of events) if (e.name === 'RenderSurfaceReasonCount') for (const [k, n] of Object.entries(e.args)) if (k !== 'total' && typeof n === 'number' && n) (when[k] ??= new Map()).set(Math.floor(at(e.ts)), n);
  console.log('passes because of', JSON.stringify(reasons), Object.entries(when).map(([k, m]) => `\n   ${k}: ${[...m].filter(([t]) => t % 2 === 0).map(([t, n]) => `${t}s:${n}`).join(' ')}`).join(''));
  const by = new Map(); // what it is -> when its tiles were painted
  for (const e of tiles) {
    const id = String(e.args.tileData?.layerId);
    const name = owners.get(id) ?? `layer ${id}`;
    by.set(name, (by.get(name) ?? []).concat(at(e.ts)));
  }
  for (const [name, when] of [...by].sort((a, b) => b[1].length - a[1].length).slice(0, 25)) {
    const spells = [];
    for (const t of when) if (t - (spells.at(-1)?.[1] ?? -9) < 0.2) spells.at(-1)[1] = t;
      else spells.push([t, t]);
    console.log(`${String(when.length).padStart(5)} tiles  ${name}  ${spells.slice(0, 8).map((q) => q.map((t) => t.toFixed(1)).join('-')).join(' ')}`);
  }
}
