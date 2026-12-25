// Proves of the moment in which she wants him to sing (web/singalong.js, web/singer.js) what has to be true of it, on the real page and in every frame of it:
// every gesture begins on a beat, the camera rests before her, she is whole in the picture, and neither she nor a call of hers is over the line.
//   node tools/stage/singtest.mjs <recording.jsonl, made with takes.py --along> [--size 1088x821]
import assert from 'assert/strict';
import fs from 'fs';
import { open } from './page.mjs';
const args = process.argv.slice(2);
const at = args.indexOf('--size');
const [w, h] = (at < 0 ? '1088x821' : args.splice(at, 2)[1]).split('x').map(Number);
const ON = 0.04; // s from a beat
const rows = fs.readFileSync(args[0], 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)).filter(Boolean);
const song = rows.filter((m) => m.type === 'data' && m.key === 'music').at(-1).value;
assert.ok(song.along, `${song.title} has no such moment`);

const { page, feed, close, said } = await open({ w, h });
await feed(rows, song);
await page.waitForFunction(() => __stage.take?.way);
const laid = await page.evaluate(() => __stage.take.way.along && { ...__stage.take.way.along, boards: null });
assert.ok(laid, 'the way has no place for it');
/** Runs in the page: when her hands begin to go from one pose to another, asked of the pose alone. */
const begins = await page.evaluate(async () => {
  const { played } = await import('/singer.js');
  const { along } = __stage.take.way;
  const out = [];
  for (const { t, do: what } of along.steps) {
    const still = played(along, t - 1e-4, 0)?.pose.slice() ?? null;
    let from = t - 0.2;
    const far = (a, b) => Math.hypot(...a.map((v, k) => v - b[k]));
    for (let u = t; u < t + 0.6; u += 1 / 240) {
      const now = played(along, u, 0);
      if (!still ? now?.k > 0.01 : !now || now.k < 0.99 || far(now.pose, still) > 0.02) { from = u; break; }
    }
    out.push({ what, t, from });
  }
  return out;
});
const { beats } = song.beats;
for (const { what, t, from } of begins) {
  const off = Math.min(...beats.map((b) => Math.abs(b - from)));
  console.log(`${what} at ${t.toFixed(2)} s, seen to begin ${(off * 1000).toFixed(0)} ms from a beat`);
  assert.ok(off <= ON, `${what} begins ${off.toFixed(3)} s from a beat`);
}
await page.evaluate(([from, till]) => {
  const { take } = __stage;
  const v = __stage.velodies.get('velody');
  const seen = (window.seen = []);
  const { frame, card: make } = take;
  let card = null;
  take.card = function (layer, ...args) {
    const c = make.call(this, layer, ...args);
    card = { layer, c };
    return c;
  };
  take.frame = function (t, ...rest) {
    card = null;
    const drawn = frame.call(this, t, ...rest);
    if (!drawn || !card || t < from || t > till) return drawn;
    const { layer, c } = card;
    const [W, H] = [innerWidth, innerHeight];
    const m = layer.view;
    const spot = (p) => {
      const q = [0, 1, 3].map((r) => m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r]);
      return [((q[0] / q[2] + 1) / 2) * W, ((1 - q[1] / q[2]) / 2) * H];
    };
    const k = c.mine.r / 92; // m in a point of the picture of her
    const unit = (a) => { const l = Math.hypot(...a) || 1; return a.map((x) => x / l); };
    const [X, Y] = [unit(c.x), unit(c.y)];
    const on = (x, y) => spot([c.mine.x, c.mine.y, c.mine.z].map((o, i) => o + X[i] * (x - 384) * k + Y[i] * (768 * 0.54 - y) * k));
    const { at } = v.body;
    const hers = ['head', 'tipL', 'tipR'].map((n) => {
      const [a, b] = [on(at[n].x, at[n].y), on(at[n].x + at[n].r, at[n].y)];
      return [...a, Math.hypot(a[0] - b[0], a[1] - b[1])];
    });
    const boxes = take.verses.sheets.filter((s) => s.shown && s.board.scene === layer.scene && t < s.board.till).map((s) => ({ n: s.board.n, call: !!s.board.call, along: !!s.board.along, sung: t > s.board.t0 && t < s.board.read, box: take.verses.boxOf(s, layer, W, H) }));
    seen.push({ t, eye: [...layer.cam.eye], hers, boxes, gaze: [v.facing.yaw + v.head.yaw.x + (v.eyes.yaw.x - v.head.yaw.x) * 0.8], step: v.act ? take.singer.now?.step : null });
    return drawn;
  };
}, [laid.from - 1, laid.till]);
await page.evaluate((t) => player.to(t), laid.hold[0] - 3);
await page.waitForFunction((t) => player.now() > t, laid.till + 0.5, { timeout: 120000 });
const seen = await page.evaluate(() => window.seen);
assert.ok(seen.length > (laid.till - laid.from) * 15, `only ${seen.length} pictures`);
const over = (box, [x, y, r]) => { // how far a circle reaches into a box, in its radii
  const d = Math.hypot(x - Math.max(box[0], Math.min(x, box[2])), y - Math.max(box[1], Math.min(y, box[3])));
  return Math.max(0, r - d) / r;
};
const bad = { out: [0], covered: [0], crossed: [0], cut: [0] };
const note = (key, v, t, what) => v > bad[key][0] && (bad[key] = [v, +t.toFixed(2), what]);
const least = { line: Infinity, call: Infinity };
for (const s of seen) if (s.t > laid.from + 1 && s.t < laid.till - 0.2) {
  for (const [x, y, r] of s.hers) note('out', Math.max(r * 0.9 - x, x + r * 0.9 - w, r * 0.9 - y, y + r * 0.9 - h) / Math.min(w, h), s.t, s.step);
  for (const { n, call, along, box, sung } of s.boxes) {
    if (!call && !along) continue;
    note('cut', Math.max(-box[0], box[2] - w, -box[1], box[3] - h) / Math.min(w, h), s.t, n);
    if (!call && !sung) continue;
    for (const c of s.hers) if (!call) note('covered', over(box, c), s.t, `line ${n}, ${s.step}`);
    if (call) for (const o of s.boxes) if (!o.call && o.along) note('crossed', Math.min(box[2], o.box[2]) - Math.max(box[0], o.box[0]) > 0 && Math.min(box[3], o.box[3]) - Math.max(box[1], o.box[1]) > 0 ? 1 : 0, s.t, `${n} and ${o.n}`);
    least[call ? 'call' : 'line'] = Math.min(least[call ? 'call' : 'line'], box[3] - box[1]);
  }
}
const rest = seen.filter((s) => s.t > laid.from + 1 && s.t < laid.till - 0.5);
const went = Math.hypot(...rest[0].eye.map((v, k) => v - rest.at(-1).eye[k]));
const eyes = Math.max(...seen.filter((s) => s.step === 'out' || s.step === 'call').map((s) => Math.abs(s.gaze[0])));
console.log(`${seen.length} pictures; the camera goes ${went.toFixed(2)} m in ${(rest.at(-1).t - rest[0].t).toFixed(1)} s; she looks ${(eyes * 57.3).toFixed(0)} degrees past the lens at most; the line is ${least.line.toFixed(0)} px high, a call ${least.call.toFixed(0)} px`);
console.log(JSON.stringify(bad));
assert.ok(bad.out[0] < 0.01, `she is not whole in the picture: ${bad.out}`);
assert.ok(bad.cut[0] < 0.01, `lettering is cut off: ${bad.cut}`);
assert.ok(bad.covered[0] < 0.25, `she is over the line: ${bad.covered}`);
assert.equal(bad.crossed[0], 0, `a call is over the line: ${bad.crossed}`);
assert.ok(went < 3, `the camera does not rest: ${went} m`);
await close();
assert.deepEqual(said, []);
console.log('he is asked to sing');
