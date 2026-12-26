// Looks at the drawn pictures of a whole song, one after the other: nothing that is in the picture may appear or be gone at once. taketest.mjs asks the camera
// whether the take is one; this asks what is seen. Wherever a part of the picture changes more from one picture to the next than just before and after, and
// wherever the page draws another set of scenes, the time between the two is halved again and again: what moves then changes less and less, what pops does not.
//   node tools/stage/poptest.mjs <recording.jsonl> [--size 1088x821] [--from s] [--to s] [--shots folder]      (exit code 1 when something pops)
import { execFileSync } from 'child_process';
import fs from 'fs';
import path from 'path';
import { open } from './page.mjs';
const args = process.argv.slice(2);
const option = (name, or) => {
  const i = args.indexOf(`--${name}`);
  return i < 0 ? or : args.splice(i, 2)[1];
};
const [w, h] = option('size', '1088x821').split('x').map(Number);
const [from, shots] = [Number(option('from', 0)), option('shots', '')];
const till = Number(option('to', Infinity));
const rows = fs.readFileSync(args[0], 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
const song = rows.filter((m) => m.type === 'data' && m.key === 'music').at(-1).value;
const { page, feed, close, said } = await open({ w, h });
await feed(rows, song);
await page.waitForFunction(() => __stage.take?.way);

await page.evaluate(([w, h]) => {
  const { take } = __stage;
  window.LEAST = 7; // of 255 over a part of the picture; less is the flicker of things that are nearly as far away as each other
  const frame = take.frame.bind(take);
  take.frame = () => true; // from now on only we draw
  take.still = true;
  take.size(w, h, 0.3);
  const { gl } = take.space;
  const [W, H] = [take.canvas.width, take.canvas.height];
  const [NX, NY] = w > h ? [16, 12] : [10, 20];
  const has = { points: 1, mirror: true, motes: 0, glow: true };
  const sig = { pulse: 0, bass: 0, energy: 0.6 };
  const her = __stage.velodies.get('velody');
  Object.assign(take, { scale: 1, many: 0 });
  const paint = take.painter.paint.bind(take.painter);
  let paintedAt;
  take.painter.paint = () => {
    if (paintedAt === take.painter.dpr) return;
    paint();
    if (take.painter.painted) paintedAt = take.painter.dpr;
  };
  const draw = take.verses.draw;
  const eye = (window.eye = {
    W, H,
    ready: (t) => {
      const { way } = take;
      const s = way.scene(t);
      const { k } = s;
      take.furnish(t);
      take.upload((s.t + s.end) / 2); // here everything may wait until it is built, also at a link
      const near = way.scenes.slice(Math.max(0, k - 1), k + 2).map((s) => take.sets.get(s));
      for (const q of near) if (q?.done) q.lit = 1;
      return near.every((q) => q?.done);
    },
    shot(t, dt, words = true) {
      take.verses.draw = words ? draw : () => {};
      frame(t, dt, sig, has, her, 0);
      const px = new Uint8Array(W * H * 4);
      gl.readPixels(0, 0, W, H, gl.RGBA, gl.UNSIGNED_BYTE, px);
      return px;
    },
    /** How much each part of the picture changed: the mean over it, of 255. */
    apart(a, b) {
      const [sum, n] = [new Float32Array(NX * NY), new Float32Array(NX * NY)];
      for (let y = 0; y < H; y++) for (let x = 0; x < W; x++) {
        const i = (y * W + x) * 4;
        const c = Math.floor((y * NY) / H) * NX + Math.floor((x * NX) / W);
        sum[c] += Math.max(Math.abs(a[i] - b[i]), Math.abs(a[i + 1] - b[i + 1]), Math.abs(a[i + 2] - b[i + 2]));
        n[c]++;
      }
      return sum.map((v, k) => v / n[k]);
    },
    what: (t) => take.layers(t, sig).map((l) => `${l.scene.k}${l.pane ? 'p' : ''}${l.over ? 'o' : ''}${l.sky ? 's' : ''}`).join(' '),
    /** Halves the time between two pictures until of the change in one part only what pops is left. */
    halve(a, b, part) {
      take.space.rest = () => {}; // what stands back behind a line follows the time, and here the time goes to and fro
      let [x, y] = [eye.shot(a, 0, false), eye.shot(b, 0, false)];
      for (let k = 0; k < 9; k++) {
        const m = (a + b) / 2;
        const z = eye.shot(m, 0, false);
        const [p, q] = [eye.apart(x, z), eye.apart(z, y)].map((d) => d[part]);
        if (p > q) [b, y] = [m, z];
        else [a, x] = [m, z];
      }
      delete take.space.rest;
      const d = eye.apart(x, y);
      return { at: (a + b) / 2, most: d[part], parts: d.filter((v) => v > LEAST).length, pair: [x, y] };
    },
  });
  Object.assign(window, { gone: { old: null, before: [], names: '' } });
}, [w, h]);

const STEP = 1 / 30;
const end = Math.min(till, song.duration - 0.2);
const found = [];
const words = [];
for (let t = from; t < end; ) {
  await page.waitForFunction((t) => eye.ready(t), t, { polling: 20, timeout: 60000 });
  const got = await page.evaluate(([from, to, STEP]) => {
    const { gone } = window;
    const { take } = __stage;
    const out = { pops: [], words: [], t: to };
    const began = performance.now();
    for (let t = from; t < to; t += STEP) {
      if (!eye.ready(t) || performance.now() - began > 4000) return { ...out, t };
      const px = eye.shot(t, STEP);
      const names = eye.what(t);
      const d = gone.old && eye.apart(gone.old, px);
      if (d) {
        gone.before.push({ t, d, other: names !== gone.names, names: `${gone.names} > ${names}` });
        if (gone.before.length > 5) gone.before.shift();
        const [a, b, m, c, e] = gone.before;
        if (e) {
          const jumps = m.d.map((v, k) => v - 1.6 * Math.max(a.d[k], b.d[k], c.d[k], e.d[k]));
          const jump = Math.max(...jumps);
          if (jump > 5 || m.other) {
            const r = eye.halve(m.t - STEP, m.t, jumps.indexOf(jump));
            const row = { t: +r.at.toFixed(3), most: +r.most.toFixed(1), parts: r.parts, names: m.names };
            if (jump > 14 && m.names.split(' > ')[0].match(/\d+/g).some((k) => ![...take.sets.keys()].some((q) => q.k === +k))) Object.assign(row, { most: +jump.toFixed(1), parts: '?', names: `${m.names} (let go: it does not come back)` });
            if (row.most > LEAST) out.pops.push({ ...row, pair: [...r.pair].map((p) => btoa(p.reduce((s, v) => s + String.fromCharCode(v), ''))) });
            else if (jump > 14) out.words.push({ t: +m.t.toFixed(2), jump: +jump.toFixed(0) });
            eye.shot(t, 0);
          }
        }
      }
      Object.assign(gone, { old: px, names });
    }
    return out;
  }, [t, Math.min(end, t + 4), STEP]);
  found.push(...got.pops);
  words.push(...got.words);
  t = Math.max(got.t, t + 1e-9);
}
const { W, H } = await page.evaluate(() => ({ W: eye.W, H: eye.H }));
await close();
if (shots && found.length) {
  fs.mkdirSync(shots, { recursive: true });
  for (const f of found) {
    const raw = path.join(shots, 'pair.raw');
    fs.writeFileSync(raw, Buffer.concat(f.pair.map((p) => Buffer.from(p, 'base64'))));
    execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-f', 'rawvideo', '-pix_fmt', 'rgba', '-s', `${W}x${H}`, '-i', raw, '-vf', 'vflip,format=yuvj420p,tile=2x1:padding=4', '-frames:v', '1', path.join(shots, `${f.t.toFixed(2).padStart(6, '0')}.jpg`)]);
    fs.rmSync(raw);
  }
}
for (const f of found) console.log(`POPS at ${f.t} s: ${f.most} of 255 in the part that changes most, ${f.parts} parts; scenes ${f.names}`);
if (words.length) console.log(`letters or she change at once at ${words.map((q) => `${q.t}s (${q.jump})`).join(' ')}`);
for (const s of said) console.log(s);
console.log(found.length ? `${found.length} pops` : 'nothing pops');
process.exit(found.length ? 1 : 0);
