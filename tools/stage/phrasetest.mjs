// What the waves of Velody's dances promise, and the joints of a hand that was seen: a wave goes down her spine and out along her arms one
// joint after another, the mirror shows the mirror of it, and nothing of a move is left in her when something else has begun.
//   node tools/stage/phrasetest.mjs [test ...]     (exit code 1 when one fails; WEB=dir tests another copy of the page)
import assert from 'assert';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
const WEB = path.resolve(process.env.WEB || path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web'));
const wanted = process.argv.slice(2);
const { Body, pose, REST, SIZE } = await import(`${WEB}/body.js`);
const { STEP } = await import(`${WEB}/moves.js`);
const { Dancer, FINE, refine, Repertoire } = await import(`${WEB}/dance.js`);
const known = new Repertoire(async (file) => (file === 'dance/dances.json' ? JSON.parse(fs.readFileSync(`${WEB}/${file}`)) : null));
await known.ready;

const WAVES = ['wave-roll', 'body-wave', 'side-wave', 'body-roll', 'bogle', 'fan-wave'];
const [CHEST, BACK, WAIST, HIPS] = [0, 1, 2, 3];
const LIMB = 4, BEND = 18; // where in the detail limbs and fingers begin
const arm = (right) => [0, 1, 2].map((i) => LIMB + right * 7 + i);
const knee = (right) => LIMB + right * 7 + 4;
const index = (right) => [3, 4, 5].map((i) => BEND + right * 15 + i);
const BEAT = 0.5; // s, and a count

const fine = (move, count, mirrored = false) => refine(move, count, mirrored, new Float32Array(FINE));
/** The count at which a joint is farthest from where it rests. */
function peak(move, k) {
  const still = fine(move, 0)[k];
  let best = [-1, 0];
  for (let i = 0; i <= move.counts * 100; i++) {
    const far = Math.abs(fine(move, i / 100)[k] - still);
    if (far > best[0]) best = [far, i / 100];
  }
  return best[1];
}
const rises = (list, what) => list.forEach((v, i) => assert(i === 0 || v > list[i - 1], `${what}: ${list.join(' ')}`));

const music = (id = 'made up') => {
  const beats = Array.from({ length: 65 }, (_, i) => i * BEAT);
  return { id, title: id, beats: { tempo: 120, beats, downbeats: beats.map((_, i) => i).filter((i) => i % 4 === 0), sections: [0], duration: 32.5, fps: 10, energy: Array(325).fill(0.5) } };
};
const slot = (from, counts, name, more) => ({ from, counts, name, is: 'verse', mirrored: false, scale: 1, ...more });
/** A dancer whose choreography is exactly this. */
function dancing(...slots) {
  const d = new Dancer(known);
  d.learn(music());
  d.score.slots = slots;
  return d;
}
const out = REST.slice();
/** Her detail at a count. */
const at = (d, count, k) => (d.at(count * BEAT, out, k), [...d.detail.spine, ...d.detail.limbs, ...d.detail.bends]);
const quiet = (v, what) => {
  assert(v.slice(0, BEND).every((x) => x === 0), `${what}: a joint is still moved: ${v.slice(0, BEND).join(' ')}`);
  assert(v.slice(BEND).every((x) => x === -1), `${what}: a finger is still held`);
};
const near = (a, b, what, by = 1e-5) => a.forEach((v, i) => assert(Math.abs(v - b[i]) < by, `${what}: ${v} for ${b[i]} at ${i}`));

const base64 = (list) => Buffer.from(list.buffer).toString('base64');
const [COUNTS, KEYS] = [4, 8], ROWS = COUNTS * KEYS + 1;
/** A learned move that nobody has ever danced. */
const learned = () => {
  const table = new Int8Array(ROWS * SIZE);
  for (let i = 0; i < ROWS; i++) pose({ hips: [8 * Math.cos((Math.PI * i) / KEYS), 8, 0] }).forEach((v, k) => { table[i * SIZE + k] = Math.max(-127, Math.min(127, Math.round(v / STEP[k]))); });
  return { table: base64(table), counts: COUNTS, keys: KEYS };
};
/** Every joint has a value of its own, that grows by one a row; the root of the left index is not seen in rows 10 to 12. */
const bends = () => {
  const list = new Uint8Array(ROWS * 30);
  for (let i = 0; i < ROWS; i++) for (let k = 0; k < 30; k++) list[i * 30 + k] = k === 3 && i >= 10 && i <= 12 ? 255 : k * 4 + i;
  return base64(list);
};

const TESTS = {
  'a wave goes down the spine into the knees, and she is still where it begins and ends': () => {
    for (const name of WAVES) {
      const m = known.move(name);
      rises([CHEST, BACK, WAIST, HIPS, knee(1)].map((k) => peak(m, k)), name);
      const crest = fine(m, peak(m, CHEST));
      assert(crest[CHEST] * crest[WAIST] < 0, `${name}: chest and waist go the same way, that is no S`);
      for (const count of [0, m.counts]) assert(fine(m, count).slice(0, BEND).every((v) => v === 0), `${name}: a joint is moved on count ${count}`);
      for (let c = 0; c <= m.counts; c += 0.05) {
        const v = fine(m, c);
        assert(v.slice(0, LIMB).every((x) => Math.abs(x) <= 1) && v.slice(BEND).every((x) => x >= 0 && x <= 1), `${name}: out of its range at ${c}`);
      }
    }
  },
  'it leaves through shoulder, elbow, wrist and finger; what comes in at a hand goes the other way': () => {
    for (const name of WAVES) {
      const m = known.move(name);
      rises([...arm(1), ...index(1)].map((k) => peak(m, k)), `${name}, right`);
      const left = [...arm(0), ...index(0)].map((k) => peak(m, k));
      if (name !== 'body-wave' && name !== 'fan-wave') rises(left, `${name}, left`);
      else {
        rises([index(0)[2], index(0)[0], arm(0)[1], arm(0)[0]].map((k) => peak(m, k)), `${name}, left`);
        assert(peak(m, arm(0)[0]) < peak(m, CHEST) + 0.2 && peak(m, CHEST) < peak(m, index(1)[0]), `${name}: not from hand to hand`);
      }
    }
  },
  'a mirror turns every side and changes no finger; the next time round the wave comes back': () => {
    for (const name of WAVES) {
      const m = known.move(name);
      for (const c of [0.4, 1.1, 1.7, 2.6]) {
        const v = fine(m, c), w = fine(m, c, true);
        for (let k = 0; k < LIMB; k++) assert.equal(w[k] + v[k], 0);
        for (let k = 0; k < 7; k++) assert.equal(w[LIMB + k] + v[LIMB + 7 + k], 0);
        for (let k = 0; k < 15; k++) assert.equal(w[BEND + k], v[BEND + 15 + k]);
      }
      const d = dancing(slot(0, 8, name)), c = peak(m, CHEST);
      near([at(d, c)[CHEST]], [-at(d, c + 4)[CHEST]], name);
    }
  },
  'no other move has anything of it': () => {
    for (const name of Object.keys(known.moves)) if (!WAVES.includes(name)) quiet([...fine(known.move(name), 1.3)], name);
  },
  'nothing comes before a wave begins, nothing jumps when it is cut off, and nothing stays': () => {
    const d = dancing(slot(0, 8, 'heart-point'), slot(8, 2, 'body-wave'), slot(10, 6, 'heart-point'));
    let last = null;
    for (let c = 6; c < 11; c += 1 / 120) {
      const v = at(d, c);
      if (c < 7.5 || c > 10) quiet(v, `count ${c.toFixed(2)}`);
      last?.slice(0, BEND).forEach((x, k) => assert(Math.abs(x - v[k]) < 0.1, `joint ${k} jumps by ${v[k] - x} at ${c.toFixed(2)}`));
      last = v;
    }
  },
  'the end of a song, another song and a rest leave her joints alone': () => {
    const d = dancing(slot(0, 32, 'body-roll'));
    const moves = () => assert(at(d, 1.2).slice(0, LIMB).some((v) => Math.abs(v) > 0.3), 'there is no wave to begin with');
    const now = () => [...d.detail.spine, ...d.detail.limbs, ...d.detail.bends];
    moves();
    d.forget();
    quiet(now(), 'forgotten');
    assert.equal(d.at(0.6, out), false);
    d.learn(music());
    d.score.slots = [slot(0, 32, 'body-roll')];
    moves();
    d.learn(music('another'));
    quiet(now(), 'another song');
    d.score.slots = [slot(0, 32, 'body-roll')];
    moves();
    d.ask('rest', 1.2 * BEAT);
    for (const c of [4, 5.2, 9.4, 13]) quiet(at(d, c), `resting at ${c}`);
  },
  'wherever he goes in the song she is as if she had always been there': () => {
    const phrase = () => dancing(slot(0, 8, 'bogle'), slot(8, 8, 'side-wave', { mirrored: true }));
    const d = phrase();
    for (const c of [1.2, 9.5, 2.1, 15.7, 0.9, 7.8]) assert.deepEqual(at(d, c), at(phrase(), c), `after going to ${c}`);
    at(d, 2);
    d.leave(); // the plan changed here, and then he goes back
    at(d, 0.5);
    assert.deepEqual(at(d, 2.1), at(phrase(), 2.1), 'a change long past comes back');
  },
  'an arm with the microphone, a hand with a shape and a stunt are left alone': () => {
    const d = dancing(slot(0, 8, 'body-wave')), before = at(d, 1.75);
    const b = new Body(), grip = { pose: REST, armR: 1, shapeR: 'grip' };
    b.aim(out, grip, d.spare(1, grip));
    assert(b.fineTo.slice(11, 14).every((v) => v === 0) && b.knownTo.slice(15).every((v) => v === 0), 'the wave shakes the microphone');
    near([...b.fineTo.slice(0, 11), ...b.fineTo.slice(14)], [...before.slice(0, 11), ...before.slice(14, BEND)], 'the rest of her');
    const sing = { pose: REST, trunk: 0.85, armL: 0.4 };
    at(d, 1.75);
    b.aim(out, sing, d.spare(0.8, sing));
    assert(before.slice(0, LIMB).some((v) => Math.abs(v) > 0.01), 'no wave in the sample');
    near([...b.fineTo.slice(0, LIMB)], before.slice(0, LIMB).map((v) => v * 0.8 * 0.15), 'the singer leaves 15% of the wave');
    near([...b.fineTo.slice(4, 7)], before.slice(4, 7).map((v) => v * 0.8 * 0.6), 'a partially occupied arm');
    at(d, 1.75);
    const aloft = d.spare(0, null);
    quiet([...aloft.spine, ...aloft.limbs, ...aloft.bends], 'in the air');
    near(at(d, 1.75, 0.5).slice(0, BEND), before.slice(0, BEND).map((v) => v / 2), 'danced by half');
  },
  'every joint of a hand that was seen, in the point and in the whole dance, between two rows and in the mirror': () => {
    const point = known.point({ name: 'seen', ...learned(), bends: bends(), hands: ['vee', 'soft'], full: { ...learned(), bends: bends(), from: 0, seen: [[0, 4]] } });
    for (const m of [point, point.full]) {
      const row = (r) => Array.from({ length: 30 }, (_, k) => (k * 4 + r) / 254);
      near(fine(m, 3 / KEYS).slice(BEND), row(3), 'on a row');
      near(fine(m, 3.5 / KEYS).slice(BEND), row(3.5), 'between two');
      near(fine(m, 99).slice(BEND), row(ROWS - 1), 'after the last');
      near(fine(m, 3 / KEYS, true).slice(BEND), [...row(3).slice(15), ...row(3).slice(0, 15)], 'in the mirror');
      const d = dancing(slot(0, 4, m.name, { move: m, is: 'point', hands: m.hands }));
      const root = (r) => at(d, r / KEYS)[BEND + 3];
      assert.equal(root(11), -1, 'a gap is filled with something');
      assert(Math.abs(root(9.25) - 21 / 254) < 1e-5 && root(9.75) === -1 && Math.abs(root(12.75) - 25 / 254) < 1e-5, 'the edges of the gap');
      assert(at(d, 11 / KEYS).slice(BEND + 4).every((v) => v >= 0), 'one joint takes the others with it');
    }
  },
  'broken joints cost only themselves': () => {
    const whole = known.point({ name: 'whole', ...learned() });
    for (const broken of ['%%%', 'AAAA', '', 7, null, {}]) {
      const m = known.point({ name: 'whole', ...learned(), bends: broken, full: { ...learned(), bends: broken, from: 0, seen: [[0, 4]] } });
      assert.deepEqual(m.data, whole.data);
      assert.deepEqual(m.full.data, whole.data);
      quiet(at(dancing(slot(0, 4, m.name, { move: m, is: 'point' })), 1.3), `joints ${JSON.stringify(broken)}`);
    }
    const own = new Repertoire(async (file) => (file === 'dance/dances.json' ? { made: { moves: { plain: { text: '4 smooth | 0 hips-10,4 | 2 hips10,4', bends: '%%%' } } } } : null));
    return own.ready.then(() => quiet([...fine(own.move('plain'), 1)], 'a move in counts'));
  },
};

let failed = 0;
for (const [name, test] of Object.entries(TESTS)) {
  if (wanted.length && !wanted.some((w) => name.includes(w))) continue;
  try {
    await test();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}\n     ${e.message}`);
  }
}
process.exit(failed ? 1 : 0);
