// The letters on the real page: they are drawn, in the colour they should have, move to another place, leave with their answer, and are plain
// text where they cannot be drawn.    node tools/stage/lettertest.mjs          (from backend/tests/test_stage_letters.py)
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { CPU } from './room.mjs';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const CHROME = '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome';
const WEB = path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web');
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.json': 'application/json', '.wasm': 'application/wasm' };
const server = createServer((q, r) => {
  const name = q.url.split('?')[0];
  const at = WEB + (name === '/' ? '/index.html' : name);
  if (!fs.existsSync(at)) return r.writeHead(404).end();
  r.writeHead(200, { 'content-type': TYPES[path.extname(at)] ?? 'application/octet-stream' }).end(fs.readFileSync(at));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: CHROME, headless: true, args: CPU });
const errors = [];
async function page(before) {
  const p = await browser.newPage({ viewport: { width: 420, height: 640 } });
  p.on('pageerror', (e) => errors.push(String(e.stack || e)));
  if (before) await p.addInitScript(before);
  await p.goto(`http://127.0.0.1:${server.address().port}/?app=1`);
  await p.waitForFunction(() => window.__stage && window.__frames() > 5);
  await p.waitForFunction(() => window.__stage.letters, null, { timeout: 8000 });
  return p;
}
const box = [50, -750, 850, -750, 850, 50, 50, 50];
const glyphs = { font: 'Test|400', glyphs: { ㅁ: { w: 900, p: [{ c: [[box]], h: [box] }] } } };
/** How much of a part of the screen is red. */
const red = (p, [x, y, w, h]) => p.screenshot({ clip: { x, y, width: w, height: h } }).then((png) => p.evaluate(async (src) => {
  const img = new Image();
  img.src = `data:image/png;base64,${src}`;
  await img.decode();
  const g = new OffscreenCanvas(img.width, img.height).getContext('2d');
  g.drawImage(img, 0, 0);
  const d = g.getImageData(0, 0, img.width, img.height).data;
  let n = 0;
  for (let i = 0; i < d.length; i += 4) n += d[i] > 150 && d[i + 1] < 110 && d[i + 2] < 110;
  return n / (d.length / 4);
}, png.toString('base64')));
const say = (p, xml, stream = 'a') => p.evaluate(([xml, stream]) => __stage.handle({ type: 'cue', stream, seq: 1, xml }), [xml, stream]);
const top = [60, 90, 300, 130];
const low = [60, 340, 300, 140];

const p = await page();
await p.evaluate(() => {
  __stage.handle({ type: 'moment', id: 1 });
  __stage.handle({ type: 'stream', id: 'a', state: 'start' });
});
await say(p, '<cue id="scene" op="scene" palette="#ff2020 #20ff20 #2020ff #ffffff #000000" ink="#ffffff"></cue>');
await say(p, '<cue id="big" layer="letters" font="Test|400" matter="print" color="1" place=".1 .1 .8 .25" in="still" hold="" out="still">ㅁㅁ</cue>');
await p.waitForTimeout(500);
assert.ok((await red(p, top)) < 0.02, 'drawn without its shapes');
await p.evaluate((value) => __stage.handle({ type: 'data', key: 'glyphs big', value }), glyphs); // the shapes may be late
await p.waitForTimeout(2200);
const there = await red(p, top);
assert.ok(there > 0.25, `the word is not there: ${there.toFixed(3)}`);
assert.equal(await p.evaluate(() => document.querySelectorAll('.cue').length), 0, 'it is no element of the page');
await say(p, '<cue op="patch" id="big" place=".1 .58 .8 .25"></cue>');
await p.waitForTimeout(1500);
assert.ok((await red(p, top)) < 0.02 && (await red(p, low)) > 0.25, 'it did not move to its new place');
await p.evaluate(() => __stage.handle({ type: 'moment', id: 2 }));
await p.waitForTimeout(120);
assert.ok((await p.evaluate(() => __stage.letters.type.count)) > 0, 'cut off in the middle of the screen');
await p.waitForTimeout(1600);
assert.equal(await p.evaluate(() => __stage.letters.type.count), 0, 'it stayed behind');

const without = await browser.newPage({ viewport: { width: 420, height: 640 } });
await without.addInitScript(() => {
  const get = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = function (kind, ...a) { return kind === 'webgl2' && this.id === 'letters' ? null : get.call(this, kind, ...a); };
});
without.on('pageerror', (e) => errors.push(String(e.stack || e)));
await without.goto(`http://127.0.0.1:${server.address().port}/?app=1`);
await without.waitForFunction(() => window.__stage && window.__frames() > 30);
await without.evaluate(() => {
  __stage.handle({ type: 'moment', id: 1 });
  __stage.handle({ type: 'stream', id: 'a', state: 'start' });
});
await say(without, '<cue id="big" layer="letters" font="Test|400" place=".1 .1 .8 .25" in="drop">같은 <b size="2">말</b></cue>');
await without.waitForFunction(() => /같은\s*말/.test(document.querySelector('.cue')?.textContent ?? ''), null, { timeout: 8000 });
assert.deepEqual(errors, []);
await browser.close();
server.close();
console.log('letters: drawn, moved, gone, and text without a graphics card');
