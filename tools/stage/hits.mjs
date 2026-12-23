// How far her hits are from the sung words: plays songs in the real page, with the plan that acting_try.py wrote or by the page's own rule,
// and compares for every act the moment of its word with the moment at which her face is there (90 % of the way) and at which what she puts on is.
//   node tools/stage/hits.mjs <plan.json> [--for seconds] [--rule]
import { createRequire } from 'module';
import { createServer } from 'http';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
const { chromium } = createRequire(import.meta.url)('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const WEB = path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web');
const args = process.argv.slice(2);
const FOR = args.includes('--for') ? +args[args.indexOf('--for') + 1] : 60;
const { music, raw } = JSON.parse(fs.readFileSync(args[0], 'utf8'));
const server = createServer((q, r) => {
  const name = path.normalize(q.url.split('?')[0]);
  const at = WEB + (name === '/' ? '/index.html' : name);
  if (!fs.existsSync(at)) return r.writeHead(404).end();
  r.setHeader('content-type', { '.html': 'text/html', '.js': 'text/javascript' }[path.extname(at)] ?? 'application/octet-stream').end(fs.readFileSync(at));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true, args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization'] });
const page = await browser.newPage({ viewport: { width: 821, height: 1088 }, deviceScaleFactor: 2.25 });
await page.goto(`http://127.0.0.1:${server.address().port}/?app=1`);
await page.waitForFunction(() => window.__stage?.velodies.get('velody').painter.mask?.ready());
await page.waitForTimeout(800);
const from = Math.max(0, (music.lyrics[0]?.t ?? 3) - 3);
const seen = await page.evaluate(async ({ music, raw, FOR, from }) => {
  const { Score, readFeel, readRows } = await import('./score.js');
  const { blend, KEYS, rise, tempo } = await import('./face.js');
  const { readLook } = await import('./wardrobe.js');
  const S = __stage, v = S.velodies.get('velody');
  S.handle({ type: 'data', key: 'music', value: music });
  if (raw) S.handle({ type: 'cue', stream: music.id, xml: `<cue op="acts" id="acts">${raw.replace(/[<>&]/g, '')}</cue>` });
  const zero = performance.now() - from * 1000;
  const tell = () => velody.receive({ type: 'music', id: music.id, position: performance.now() - zero, playing: true });
  tell();
  const timer = setInterval(tell, 200);
  const frames = [], worn = [], known = new Set();
  await new Promise((ok) => {
    const look = () => {
      const t = S.sig.t;
      frames.push([t, Float32Array.from(v.pose)]);
      for (const w of v.wardrobe.worn) if (w.k >= 0.9 && !known.has(w)) {
        known.add(w);
        worn.push([w.group, t]);
      }
      if (t < from + FOR) requestAnimationFrame(look); else ok();
    };
    requestAnimationFrame(look);
  });
  clearInterval(timer);
  const own = raw ? readRows(raw).map((a) => ({ ...a, mix: readFeel(a.feel), look: a.look.map((l) => readLook(l)).filter(Boolean) })) : [];
  const score = new Score();
  score.set(music, own, (at) => +String(at).slice(2));
  const acts = score.acts.filter((a) => a.t > from + 1 && a.t < from + FOR - 1);
  const face = [], pieces = [], late = [];
  const MOUTH = /jaw|width|round|teeth|tongue|press|corner|lip|open|bite|grit/i;
  for (const [i, a] of acts.entries()) {
    if (a.mix && !(acts[i + 1]?.t - a.t < 0.7) && !(a.t - acts[i - 1]?.t < 0.7)) {
      const early = rise(tempo(a.mix).on) + 0.05; // then her face sets out
      const start = frames.findLast(([t]) => t < a.t - early)?.[1];
      const to = blend(a.mix, new Float64Array(KEYS.length));
      const way = to.map((x, k) => (MOUTH.test(KEYS[k]) ? 0 : x - start[k])); // her mouth sings meanwhile
      const far = (p) => way.reduce((s, w, k) => s + w * (p[k] - start[k]), 0);
      const near = frames.filter(([t]) => t > a.t - early && t < a.t + 0.6).map(([t, p]) => [t, far(p)]);
      const most = Math.max(...near.map((n) => n[1]));
      face.push(near.find((n) => n[1] >= most * 0.9)[0] - a.t);
      if (Math.abs(face.at(-1)) > 0.2) late.push(`${a.t.toFixed(2)} ${JSON.stringify(a.mix)} ${Math.round(face.at(-1) * 1000)} ms, ${near.filter((_, i) => i % 6 === 0).map((n) => (n[1] / most).toFixed(2)).join(' ')}`);
    }
    for (const l of a.look ?? []) {
      const { op, name } = typeof l === 'string' ? readLook(l) ?? {} : l;
      if (op !== '+' && op !== '!') continue;
      const w = worn.find(([g, t]) => (g === name || (g === 'hair' && !worn.some(([q]) => q === name))) && Math.abs(t - a.t) < 0.8);
      if (w) pieces.push(w[1] - a.t);
    }
  }
  return { face, pieces, late, frames: frames.length };
}, { music, raw: args.includes('--rule') ? '' : raw, FOR, from });
const tell = (name, list) => {
  const s = [...list].sort((a, b) => a - b), at = (q) => Math.round(1000 * s[Math.min(s.length - 1, Math.floor(q * s.length))]);
  if (s.length) console.log(`${name}: ${s.length} hits, median ${at(0.5)} ms after the word, 10 % ${at(0.1)}, 90 % ${at(0.9)}, from ${at(0)} to ${at(1)}`);
};
console.log(`${music.title}${args.includes('--rule') ? ' (rule)' : ''}, ${FOR} s, ${seen.frames} frames`);
tell('  face', seen.face);
tell('  wardrobe', seen.pieces);
for (const l of seen.late) console.log('   ', l);
await browser.close();
server.close();
