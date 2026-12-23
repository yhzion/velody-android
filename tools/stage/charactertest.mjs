// What Velody promises as an actress: mixtures of emotions keep what each of them brings, her brows can be seen at any time, her mouth
// sings the vowels of the line, and she acts at the moment of the word.
//   node tools/stage/charactertest.mjs [test ...]     (exit code 1 when one fails; WEB=dir tests another copy of the page)
import assert from 'assert';
import { createRequire } from 'module';
import { createServer } from 'http';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const CHROME = '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome';
const WEB = path.resolve(process.env.WEB || path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web'));
const wanted = process.argv.slice(2);
const { blend, FEELINGS, KEY, KEYS, lipsAt, mouthOf, REST } = await import(`${WEB}/face.js`);
const { improvise, Score, wordsOf } = await import(`${WEB}/score.js`);

const face = (mix) => blend(mix, new Float64Array(KEYS.length));
const line = (n, t, text, step = 0.2) => {
  const size = [...text.replace(/\s/g, '')].length;
  return { n, t, end: t + size * step, text, chars: Array.from({ length: size }, (_, i) => t + i * step) };
};
const beats = { tempo: 120, beats: Array.from({ length: 160 }, (_, i) => i * 0.5), downbeatPhase: 0, sections: [0, 40], fps: 10, duration: 80, ...Object.fromEntries(['bass', 'energy', 'mid', 'high', 'onset', 'vocal'].map((k) => [k, Array(800).fill(0.6)])) };
const SONG = { id: 'song', duration: 80, beats, lyrics: [line(0, 10, '거울에 비춘 나는'), line(1, 13, '눈물이 나는 걸'), line(2, 16, '사랑한다고 말해줘'), line(3, 20, '이 밤을 달려가'), line(4, 23, '눈물이 멈추지 않아'), line(5, 26, '사랑한다고 말해줘'), line(6, 60, '마지막 노래')] };

const server = createServer((q, r) => {
  const name = path.normalize(q.url.split('?')[0]);
  const at = WEB + (name === '/' ? '/index.html' : name);
  if (!fs.existsSync(at)) return r.writeHead(404).end();
  r.setHeader('content-type', { '.html': 'text/html', '.js': 'text/javascript' }[path.extname(at)] ?? 'application/octet-stream').end(fs.readFileSync(at));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: CHROME, headless: true, args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization'] });
async function open() {
  const page = await browser.newPage({ viewport: { width: 475, height: 751 }, deviceScaleFactor: 2 });
  page.errors = [];
  page.on('pageerror', (e) => page.errors.push(String(e.stack || e).slice(0, 600)));
  await page.goto(`http://127.0.0.1:${server.address().port}/?app=1`);
  await page.waitForFunction(() => window.__stage?.velodies.get('velody').painter.mask?.ready());
  await page.waitForTimeout(600);
  return page;
}

const tests = {
  'a smile through tears keeps the smile and the tears'() {
    const m = face({ joy: 0.85, grief: 0.7 });
    assert(m[KEY.cornerL] > 0.6, 'the mouth no longer smiles');
    assert(m[KEY.tear] > 0.5, 'the tears are gone');
    assert(m[KEY.inL] > 0.5 && m[KEY.outL] < 0, 'the brows are not sad');
    const l = face({ anger: 0.9, love: 0.9 });
    assert(l[KEY.heart] > 0.62 && l[KEY.inL] < -0.4, 'angry but in love is only one of them');
  },
  'every pair of emotions is a face of its own'() {
    const all = [];
    for (const [i, a] of FEELINGS.entries()) for (const b of FEELINGS.slice(i + 1)) all.push([`${a}+${b}`, face({ [a]: 0.8, [b]: 0.7 })]);
    assert.equal(all.length, 276);
    for (const [i, [name, a]] of all.entries()) for (const [other, b] of all.slice(i + 1)) assert(Math.sqrt(a.reduce((s, v, k) => s + (v - b[k]) ** 2, 0)) > 0.25, `${name} is ${other}`);
  },
  'a weak feeling stays near her own face'() {
    const [weak, full] = [face({ anger: 0.2 }), face({ anger: 1 })];
    const far = (m) => Math.hypot(...m.map((v, i) => v - REST[i]));
    assert(far(weak) < far(full) * 0.3);
  },
  'the mouth sings the vowels of the line'() {
    assert.deepEqual(['마', '우', '이', '와', '밥'].map((c) => { const m = mouthOf(c); return [m.before, m.vowels, m.after]; }), [[true, 'a', false], [false, 'u', false], [false, 'i', false], [false, 'oa', false], [true, 'a', true]]);
    assert.deepEqual(['か', 'も', 'ん', 'フ', 'ば', 'ら'].map((c) => mouthOf(c).vowels), ['a', 'o', 'm', 'u', 'a', 'a']);
    const l = line(0, 5, '마 우', 0.5);
    assert.equal(lipsAt(l, 4.93).jaw, 0, 'the lips do not close before an m');
    assert(lipsAt(l, 5.2).jaw > 0.7, 'a is not open');
    assert(lipsAt(l, 5.7).round > 0.9, 'u is not round');
    assert.equal(lipsAt(l, 7).k, 0, 'she sings on after the line');
  },
  'every line is acted at one of its words, and neighbours differ'() {
    const acts = improvise(SONG);
    for (const l of SONG.lyrics) {
      const own = acts.filter((a) => a.line === l.n);
      assert(own.length, `nothing happens at "${l.text}"`);
      for (const a of own) assert(wordsOf(l).some((w) => Math.abs(w.t - a.t) < 1e-6), 'an act beside every word');
    }
    const main = (a) => Object.entries(a.mix).sort((x, y) => y[1] - x[1])[0][0];
    acts.slice(1).forEach((a, i) => a.hook || acts[i].hook || assert.notEqual(main(a), main(acts[i]), `the same face twice at ${a.t}`));
    const hooks = acts.filter((a) => a.hook);
    assert.equal(hooks.length, 2);
    assert.deepEqual(hooks[0].mix, hooks[1].mix, 'the hook has no face of its own');
    acts.slice(1).forEach((a, i) => assert(a.t - acts[i].t <= 10, `${a.t - acts[i].t} s without anything new`));
    assert(acts[0].t < 5 && acts.at(-1).t > 70, 'she stands still while nobody sings');
  },
  'a word that comes again moves her another way'() {
    const tears = improvise(SONG).filter((a) => (a.line === 1 || a.line === 4) && (a.mix.sad || a.mix.grief || a.mix.longing));
    assert(tears.length >= 2);
    assert.notDeepEqual(tears[0].mix, tears[1].mix);
  },
  'a plan takes the place of the rule line by line, at the word it names'() {
    const s = new Score();
    s.set(SONG, [{ line: 1, word: 2, mix: { pride: 1 } }]);
    assert.deepEqual(s.acts.filter((a) => a.line === 1).map((a) => [a.t, a.mix]), [[wordsOf(SONG.lyrics[1])[2].t, { pride: 1 }]]);
    assert(s.acts.some((a) => a.line === 2), 'the lines without a plan are empty');
    const seen = [];
    for (let t = 9; t < 30; t += 1 / 60) s.step(t, (a, wait) => seen.push([a, t + wait]));
    assert(seen.length > 5);
    for (const [a, at] of seen) assert(Math.abs(a.t - at) < 1e-6);
    const before = seen.length;
    for (const t of [12.9, 13.2, 13.5]) s.step(t, (a) => seen.push([a]));
    assert(seen.length > before && seen.at(-1)[0].t < 14.1, 'after going back in the song she waits');
  },
  async 'her brows can be seen at rest'() {
    const page = await open();
    const seen = await page.evaluate(async () => {
      const v = __stage.velodies.get('velody');
      v.blinkAt = 1e9;
      await new Promise((r) => setTimeout(r, 300));
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      const c = Object.assign(document.createElement('canvas'), { width: v.painter.canvas.width, height: v.painter.canvas.height });
      const ctx = c.getContext('2d');
      v.painter.paint();
      ctx.drawImage(v.painter.canvas, 0, 0);
      const dark = (x, y) => {
        const p = ctx.getImageData(Math.round((v.at.x + (v.matrix[0] * x + v.matrix[2] * y) - v.painter.box.x) * v.painter.dpr), Math.round((v.at.y + (v.matrix[1] * x + v.matrix[3] * y) - v.painter.box.y) * v.painter.dpr), 1, 1).data;
        return p[3] > 200 && p[0] + p[1] + p[2] < 260;
      };
      return [0, 1].map((s) => dark((v.face[40 + s * 4] + v.face[42 + s * 4]) / 2, (v.face[41 + s * 4] + v.face[43 + s * 4]) / 2 - 2.6));
    });
    assert.deepEqual(seen, [true, true]);
    assert.deepEqual(page.errors, []);
    await page.close();
  },
  async 'a feeling peaks at the moment asked for and goes again'() {
    const page = await open();
    const r = await page.evaluate(({ corner }) => {
      const v = __stage.velodies.get('velody');
      const seen = [];
      let t = v.time;
      const zero = t + 1;
      v.feel({ anger: 1 }, { at: zero, hold: 1 });
      for (let i = 0; i < 300; i++) {
        t += 1 / 60;
        v.frame(t, 1 / 60, __stage.sig);
        seen.push([t - zero, v.pose[corner]]);
      }
      return seen;
    }, { corner: KEY.inL });
    const at = (t) => r.reduce((a, b) => (Math.abs(b[0] - t) < Math.abs(a[0] - t) ? b : a))[1];
    assert(Math.abs(at(-0.45)) < 0.25, 'angry too early');
    assert(at(0.02) < -0.75, `at the word her brows are only at ${at(0.02)}`);
    assert(Math.abs(at(3.5)) < 0.15, 'it never goes');
    await page.close();
  },
  async 'a song without a plan makes her act'() {
    const page = await open();
    await page.evaluate((song) => {
      __stage.handle({ type: 'data', key: 'music', value: song });
      const zero = performance.now() - 9000;
      const tell = () => velody.receive({ type: 'music', id: 'song', position: performance.now() - zero, playing: true });
      tell();
      setInterval(tell, 250);
      window.seen = [];
      const v = __stage.velodies.get('velody');
      const feel = v.feel;
      v.feel = function (mix, how) { window.seen.push([(performance.now() - zero) / 1000, how.at - v.time, mix]); feel.call(this, mix, how); };
    }, SONG);
    await page.waitForTimeout(5200);
    const seen = await page.evaluate(() => window.seen);
    assert(seen.length >= 2, `${seen.length} acts in five seconds`);
    const due = improvise(SONG).map((a) => a.t);
    for (const [t, wait] of seen) assert(Math.min(...due.map((d) => Math.abs(d - t - wait))) < 0.05, `an act ${t + wait} that is on no word`);
    assert.deepEqual(page.errors, []);
    await page.close();
  },
};

let failed = 0;
for (const [name, test] of Object.entries(tests)) {
  if (wanted.length && !wanted.some((w) => name.includes(w))) continue;
  try {
    await test();
    console.log('ok  ', name);
  } catch (e) {
    failed++;
    console.log('FAIL', name, '\n    ', String(e.message).slice(0, 700));
  }
}
await browser.close();
server.close();
process.exit(failed ? 1 : 0);
