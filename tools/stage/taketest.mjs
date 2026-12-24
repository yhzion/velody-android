// Proves of a song's take that it is one: the camera is asked at every sixtieth of a second of the whole song, how far it moves and how far it turns from one
// to the next, in the measure of what it looks at; at the links in the measures of both sides; after winding, after the page has been opened anew, and
// when a new description comes while the song is on.
//   node tools/stage/taketest.mjs <recording.jsonl> [--size 1088x821]
import assert from 'assert/strict';
import fs from 'fs';
import { open } from './page.mjs';
const args = process.argv.slice(2);
const at = args.indexOf('--size');
const [w, h] = (at < 0 ? '1088x821' : args.splice(at, 2)[1]).split('x').map(Number);
const STEP = 0.13; // m in a sixtieth of a second, in the measure of the scene: 8 m a second
const TURN = 1.5; // degrees in the same time: 90 a second
const ROLL = 2.5; // about its own axis, only where it rolls over through a surface
const ZOOM = 0.009; // of itself, by which the lens is drawn in or out in a sixtieth of a second
const HERS = 1.3; // of the shorter side of the picture, that she is high at most: nearer to the lens she would fill it
const JERK = 0.08; // degrees by which that may differ from one to the next
const rows = fs.readFileSync(args[0], 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)).filter(Boolean);
const song = rows.filter((m) => m.type === 'data' && m.key === 'music').at(-1).value;

/** Runs in the page: what the camera does from moment to moment. */
const walk = () => {
  const { way } = __stage.take;
  const deg = 180 / Math.PI;
  const angle = (a, b) => Math.acos(Math.min(1, Math.max(-1, a[0] * b[0] + a[1] * b[1] + a[2] * b[2]))) * deg;
  const far = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
  const most = { step: [0], turn: [0], roll: [0], jerk: [0], link: [0], zoom: [0] };
  const note = (key, v, t) => v > most[key][0] && (most[key] = [v, +t.toFixed(2)]);
  const turns = [];
  const links = [];
  let old = null;
  for (let t = 0; t < way.duration; t += 1 / 60) {
    const s = way.scene(t);
    const cam = way.at(t, s);
    if (old) {
      let before = old;
      if (old.s !== s) { // the same moment asked of both sides must be the same place
        const other = way.through(way.at(t, old.s), old.s, true);
        const d = Math.max(far(other.eye, cam.eye), angle(other.look, cam.look) / 10);
        note('link', d, t);
        links.push({ t: +t.toFixed(2), kind: old.s.leave.kind, apart: d });
        before = { ...way.through(old, old.s, true), s };
      }
      const turn = angle(before.look, cam.look);
      note('zoom', Math.abs(way.zoom(t) / way.zoom(t - 1 / 60) - 1), t);
      note('step', far(before.eye, cam.eye), t);
      note('turn', turn, t);
      note('roll', angle(before.up, cam.up), t);
      if (turns.length) note('jerk', Math.abs(turn - turns.at(-1)), t);
      turns.push(turn);
    }
    old = { ...cam, s };
  }
  return { most, links, mean: turns.reduce((a, b) => a + b, 0) / turns.length };
};
/** Runs in the page: how large she gets in the picture, of its shorter side, and when. */
const nearest = () => {
  const { way } = __stage.take;
  const { tx, ty } = way.lens;
  let most = [0];
  for (let t = 0; t < way.duration; t += 1 / 60) {
    const here = way.scene(t);
    const last = way.scenes[here.k - 1];
    const s = last && t < last.leave.she ? last : here.leave && t >= here.leave.she ? way.scenes[here.k + 1] : here;
    const [x, y, z, r, leap] = way.read(s, 'she', t, [0, 0, 0, 0, 0], 5);
    const q = way.seen(way.at(t, s), [x, y + leap + r, z]);
    const far = Math.max(q[2], r * 0.2);
    if (q[2] < -r || Math.abs(q[0]) - r > far * tx || Math.abs(q[1]) - r > far * ty) continue; // out of the picture
    const high = (r / far / Math.min(tx, ty)) * way.zoom(t);
    if (high > most[0]) most = [high, +t.toFixed(2)];
  }
  return most;
};
const place = (t) => {
  const { way } = __stage.take;
  const c = way.at(t);
  return [way.scene(t).k, way.zoom(t), ...c.eye, ...c.look, ...c.up];
};
const same = (a, b, what) => a.forEach((v, k) => assert.ok(Math.abs(v - b[k]) < 1e-6, `${what}: ${a} is not ${b}`));

// Every program the page links, for a phone has room for few uniforms: WebGL2 promises 224 vectors in the shader of the pixels.
const UNIFORMS = 224;
const init = () => {
  const link = WebGL2RenderingContext.prototype.linkProgram;
  window.__programs = [];
  WebGL2RenderingContext.prototype.linkProgram = function (p) {
    window.__programs.push([this, p]);
    return link.call(this, p);
  };
};
const { page, feed, close, said } = await open({ w, h, init });
await feed(rows, song);
await page.waitForFunction(() => __stage.take?.way);
const all = await page.evaluate(walk);
console.log(JSON.stringify(all.most), 'mean turn', all.mean.toFixed(3));
for (const l of all.links) console.log(`link at ${l.t} s, ${l.kind}: both sides ${l.apart.toExponential(1)} apart`);
assert.ok(all.most.link[0] < 1e-3, 'a link has two sides');
const uniforms = await page.evaluate(() => window.__programs.filter(([gl, p]) => gl.isProgram(p)).map(([gl, p]) => {
  let n = 0;
  for (let i = 0; i < gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS); i++) {
    const u = gl.getActiveUniform(p, i);
    if (gl.getActiveUniforms(p, [i], gl.UNIFORM_BLOCK_INDEX)[0] < 0) n += ({ [gl.FLOAT_MAT4]: 4, [gl.FLOAT_MAT3]: 3, [gl.FLOAT_MAT2]: 2 }[u.type] ?? 1) * u.size; // what lies in a buffer has room of its own
  }
  return n;
}));
console.log(uniforms.length, 'programs, uniforms at most', Math.max(...uniforms));
assert.ok(uniforms.length > 10 && Math.max(...uniforms) <= UNIFORMS, `a program with ${Math.max(...uniforms)} uniforms does not link on a phone`);
assert.ok(all.most.step[0] < STEP, `a step of ${all.most.step}`);
assert.ok(all.most.turn[0] < TURN && all.most.roll[0] < ROLL, `a turn of ${all.most.turn}, a roll of ${all.most.roll}`);
assert.ok(all.most.jerk[0] < JERK, `a jerk of ${all.most.jerk}`);
assert.ok(all.most.zoom[0] < ZOOM, `the lens is drawn by ${all.most.zoom}`);
const hers = await page.evaluate(nearest);
console.log(`she is ${hers[0].toFixed(2)} of the picture at most, at ${hers[1]} s`);
assert.ok(hers[0] < HERS, `she runs into the lens at ${hers[1]} s`);
const times = [3, song.duration * 0.31, song.duration * 0.66, song.duration - 6];
const first = await page.evaluate(([f, times]) => times.map(eval(f)), [String(place), times]);
for (const t of [times[2], times[0], times[3], times[1]]) await page.evaluate((t) => player.to(t), t); // wound back and forth
await page.waitForTimeout(300);
(await page.evaluate(([f, times]) => times.map(eval(f)), [String(place), times])).forEach((p, k) => same(p, first[k], 'after winding'));
// a better measurement and a new description while the song is on: what is near stays, and no step is made anywhere
const now = song.duration * 0.3;
await page.evaluate((t) => player.to(t), now);
await page.waitForTimeout(500);
const near = [0, 1, 2, 4].map((d) => now + d);
const [before, after] = await page.evaluate(async ([f, near, rows, id, now]) => {
  const old = near.map(eval(f));
  const m = structuredClone(rows.find((r) => r.key === 'space'));
  const cut = m.value.scenes.findIndex((s) => s.t > now + 15);
  const rest = m.value.scenes.splice(cut);
  const times = rest.map((s) => s.t);
  m.value.scenes.push(...rest.reverse().map((s, k) => ({ ...s, t: times[k], link: 'into', thing: null, entry: null })));
  Object.assign(m.value, { id });
  const { laid } = __stage.take;
  __stage.handle(m);
  while (__stage.take.laid === laid) await new Promise(requestAnimationFrame);
  return [old, near.map(eval(f))];
}, [String(place), near, rows, song.id, now]);
after.forEach((p, k) => same(p, before[k], 'when the rest is another'));
const again = await page.evaluate(walk);
console.log('with a new description from', (now + 15).toFixed(0), 's on:', JSON.stringify(again.most));
assert.ok(again.most.step[0] < STEP && again.most.turn[0] < TURN && again.most.link[0] < 1e-3, JSON.stringify(again.most));
// the phone is folded, or opened, while the song is on: the camera goes over from the one way to the other
const folds = await page.evaluate(async ([w, h, t]) => {
  const { take } = __stage;
  const { laid } = take;
  const { layers } = take;
  const seen = [];
  take.layers = function (t, sig) {
    const out = layers.call(this, t, sig);
    const s = take.way.scene(t);
    const main = out.find((l) => l.scene === s);
    if (main) seen.push({ t: performance.now() / 1000, k: s.k, eye: [...main.cam.eye], look: [...main.cam.look], zoom: take.zoom(t, s), laid: take.laid });
    return out;
  };
  player.to(t);
  await new Promise((ok) => setTimeout(ok, 1500));
  seen.length = 0;
  take.size(h, w, devicePixelRatio);
  const asked = performance.now();
  while (take.laid === laid && performance.now() - asked < 60000) await new Promise(requestAnimationFrame);
  const took = (performance.now() - asked) / 1000;
  await new Promise((ok) => setTimeout(ok, 4500));
  take.layers = layers;
  const most = { step: 0, turn: 0, zoom: 0 }; // in a second
  for (let i = 3; i < seen.length; i++) {
    const [a, b] = [seen[i - 1], seen[i]];
    if (a.k !== b.k) continue;
    const dt = Math.max(1 / 60, b.t - a.t);
    most.step = Math.max(most.step, Math.hypot(...a.eye.map((v, c) => v - b.eye[c])) / dt);
    most.turn = Math.max(most.turn, (Math.acos(Math.min(1, a.look.reduce((q, v, c) => q + v * b.look[c], 0))) * 180) / Math.PI / dt);
    most.zoom = Math.max(most.zoom, Math.abs(a.zoom / b.zoom - 1) / dt);
  }
  return { took, frames: seen.length, over: take.laid > laid, most };
}, [w, h, song.duration * 0.42]);
console.log('folded:', JSON.stringify(folds));
assert.ok(folds.over, 'the way is laid for the other screen');
assert.ok(folds.most.step < STEP * 60 && folds.most.turn < TURN * 60 * 1.2 && folds.most.zoom < 1.5, 'the camera leaps when the phone is folded');
await close();
const second = await open({ w, h });
await second.feed(rows, song);
await second.page.waitForFunction(() => __stage.take?.way);
(await second.page.evaluate(([f, times]) => times.map(eval(f)), [String(place), times])).forEach((p, k) => same(p, first[k], 'on a page that has just been opened'));
await second.close();
assert.deepEqual([...said, ...second.said], []);
console.log('one take');
