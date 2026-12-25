import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { pose } from '../../backend/stage/web/body.js';
import { stageFlight, performStunt, facing } from '../../backend/stage/web/encore.js';
import { Way, planned, lens } from '../../backend/stage/web/way.js';
import { boxes } from '../../backend/stage/web/forms.js';

const rate = 30;
function plan(stunt, extra = {}, along) {
  const fixed = (v) => Float64Array.from({ length: 750 * v.length }, (_, i) => v[i % v.length]);
  const scene = { k: 0, t: 0, end: 20, pad: 75, stunt, shots: [{ from: 4, till: 12, stunt }], solid: [], boards: [],
    she: fixed([6, 0, 0, 0.42, 0]), at: fixed([0, 1.3, 0]), looks: fixed([1, 0, 0]), ups: fixed([0, 1, 0]), ...extra };
  const way = Object.assign(Object.create(Way.prototype), { seed: 13, duration: 20, along, lens: lens(475, 405), scenes: [scene] });
  stageFlight(way, scene, rate);
  return { scene, way };
}
for (const kind of ['pixel', 'flight', 'fall', 'reef']) {
  const { scene, way } = plan(kind);
  const cue = scene.encore;
  const { from, till } = cue;
  assert(from > 4 && till < 12);
  const frames = (u) => way.read(scene, 'she', from + (till - from) * u, [], 5);
  const at = frames(0.72);
  assert(Math.abs(frames(0)[4]) < 1e-8 && Math.abs(frames(1)[4]) < 1e-8);
  assert(at[4] > 0.2);
  assert.deepEqual(at.slice(0, 4), [6, 0, 0, 0.42]);
  const goals = pose(), reference = goals.slice();
  performStunt(cue, from + (till - from) * 0.72, goals);
  assert.notDeepEqual(goals, reference);
  performStunt(cue, till, reference);
  assert.deepEqual(reference, pose());
  assert.deepEqual(at, frames(0.72));
  assert.deepEqual(scene.she, plan(kind).scene.she);
  const height = (u) => way.at(from + (till - from) * u).eye[1] - 1.3;
  for (let i = 0; i <= 60; i++) {
    const u = i / 60;
    const t = from + (till - from) * u;
    const o = frames(u), cam = way.at(t);
    for (const y of [0, 4.3 * o[3]]) {
      const [, v, d] = way.seen(cam, [o[0], o[1] + y + o[4], o[2]]);
      assert(d > 0 && Math.abs(v / d) < way.lens.ty, `${kind}: entire silhouette in frame at ${t}`);
    }
    assert(height(u) >= -1e-5);
    assert(o[4] >= 0, 'a landing must not sink below the ground');
  }
  if (kind === 'fall') {
    assert(height(.5) > 5);
    assert(height(.68) - height(.78) > 2 * (height(.5) - height(.6)), 'accelerates before braking');
    assert(height(.76) - frames(.76)[4] > .8, 'the camera stays above her as she drops');
    assert(way.at((from + till) / 2).look[1] < -.1, 'the horizon rises during the hold');
  }
  if (kind === 'flight') assert(height(.48) > 6 && height(.97) < 0.5);
  if (kind === 'reef') assert(height(.2) > height(.5) && height(.8) > height(.5));
  if (kind === 'pixel') {
    assert(frames(.5)[4] === 0 && frames(.75)[4] > .5);
    assert(Math.abs(facing(cue, (from + till) / 2, 2.8)) < .25);
    assert.equal(facing(cue, till, 2.8), 2.8);
  }
  const sung = plan(kind, { boards: [{ t0: 4, read: 12, stones: [] }] });
  assert.equal(sung.way.at(8).eye[1], 1.3, 'camera follows no stunt while reading');
  if (kind !== 'reef') assert(!sung.scene.encore, 'no tiny flight or billboard over a lyric');
}
assert(!plan('flight', {}, { k: 0, hold: [6, 9] }).scene.encore);
assert(!plan('flight', { shots: [{ from: 7, till: 7.3, stunt: 'flight' }] }).scene.encore);
const chosen = plan('flight', { shots: [{ from: 2, till: 7, stunt: 'pixel' }, { from: 8, till: 18 }], marks: [{ from: 2.4, till: 6.6 }, { from: 8, till: 18 }] });
assert.equal(chosen.scene.encore.kind, 'pixel');
assert(chosen.scene.encore.from > 2.4 && chosen.scene.encore.till < 6.6);
const gap = plan('flight', { shots: [{ from: 1, till: 15 }], boards: [{ t0: 6, read: 15, stones: [] }] });
assert(gap.scene.encore.height > 4 && gap.scene.encore.till < 5.6);
assert(!plan('still', { encore: chosen.scene.encore }).scene.encore);
assert(!plan('fall', { at: new Float64Array(20) }).scene.encore);
const late = new Float64Array(750 * 5);
for (let i = 0; i < 750; i++) late.set([6, 0, 0, .42, i === 375 ? .32 : 0], i * 5);
const shots = [{ from: 1, till: 6 }, { from: 7, till: 15 }];
const early = plan('flight', { shots, she: late.slice() });
assert(early.scene.encore.till < 6, 'the second shot is already in mid-jump; use the first');
assert.deepEqual(early.scene.she.slice(285 * 5), late.slice(285 * 5), 'no lift left behind in the rejected shot');
assert(!plan('flight', { shots: [shots[0], { ...shots[1], stunt: 'flight' }], she: late }).scene.encore, 'do not move an explicitly assigned shot');
const roof = boxes({ x: 0, y: 2.4, z: 0, parts: [{ x: 0, y: 0, z: 0, w: 2, h: 1, d: 2, kind: 'block', matter: 'wood' }] }, { wood: { glow: 0 } });
const { scene: under } = plan('flight', { solid: roof });
assert(Math.max(...under.at.filter((_, i) => i % 3 === 1)) < 2.4);
assert(!under.encore);
const { scene: behind } = plan('flight', { boards: [{ t0: 0, read: 1, stones: [{ ...roof[0], x: 6 }] }] });
assert(Math.max(...behind.she.filter((_, i) => i % 5 === 4)) + 3 * .42 < 2.4);
assert(!behind.encore);
const across = plan('flight', { solid: [{ ...roof[0], x: 3, y: 4 }] });
assert(!across.scene.encore, 'a beam between the lens and performer must not wipe her out');
for (const kind of ['round', 'over']) {
  const cue = { from: 3.1, till: 4.5, kind };
  const goals = pose();
  performStunt(cue, 3.8, goals);
  assert.notDeepEqual(goals, pose());
  assert.equal(facing(cue, 3.8, 1.32), 1.32);
  const end = pose();
  performStunt(cue, 4.5, end);
  assert.deepEqual(end, pose());
}

if (process.argv.includes('--scenes')) {
  const scenes = JSON.parse(readFileSync(0, 'utf8'));
  const beats = Array.from({ length: 48 }, (_, i) => i * .5);
  const track = { id: 'sunday', duration: 24, beats: { beats, downbeats: beats.map((_, i) => i).filter((i) => i % 4 === 0) } };
  const words = [2.2, 4.1, 11.8, 14.4, 19.4].map((t, n) => ({ n, t, end: t + 1.73, text: 'A short line' }));
  for (const screen of [{ w: 475, h: 405 }, { w: 1088, h: 553 }]) {
    const direct = (name, lyrics = []) => new Way(planned({ music: { ...track, lyrics }, plan: { scenes: [scenes[name]] }, screen }));
    const base = direct('clear', words).scenes[0];
    const other = direct('clear', words.map((q) => ({ ...q, text: 'Longer words take another place beside the same stage mark' }))).scenes[0];
    assert.deepEqual(other.she, base.she, 'the space needed by the words must not make her change lanes');
    for (const name of ['over', 'round', 'pixel', 'flight', 'fall', 'reef']) {
      const prop = name === 'over' || name === 'round';
      const way = direct(name, prop ? words : []), s = way.scenes[0];
      const cue = prop ? s.crossing : s.encore;
      assert.equal(cue?.kind, name, `no ${name} at ${screen.w}`);
      if (prop) {
        assert(way.things(s, s.own).includes(cue.item));
        const p = way.hers(s, cue.item.when), q = way.hers(base, cue.item.when);
        assert(name === 'round' ? Math.hypot(p[0] - q[0], p[2] - q[2]) > .3 : p[4] > .36);
      }
      const back = Way.of(structuredClone(way.plain()));
      let prev;
      for (let i = 0; i < 60 * (cue.till - cue.from); i++) {
        const t = cue.from + i / 60, cam = way.at(t), p = way.hers(s, t);
        assert(Math.abs(p[3] - .42) < 1e-6 && p[4] >= 0);
        assert.deepEqual(back.hers(back.scene(t), t), p);
        assert.deepEqual(back.at(t), cam);
        if (prev) assert(Math.hypot(...cam.eye.map((v, k) => v - prev[k])) < .13, `camera too fast in ${name} at ${t}`);
        prev = cam.eye;
      }
    }
  }
}
console.log('camera paths, acceleration, release, buoyancy, deterministic poses, ceiling, reading, invitation, short shot OK');
