// Proves of a group on the stage of a song (web/ensemble.js), without a page, a picture or a sound: a score that is not whole is none; each dances its own dance; two
// become nine and two again; the camera stands where it was told, in the measure of the stage, and nothing is mixed across a cut, in whatever order one winds; and a
// rehearsal (rehearsal.mjs) keeps what the feet do on every screen.
//   node tools/stage/ensembletest.mjs
import assert from 'node:assert/strict';
import { AT, Body, pose, SIZE } from '../../backend/stage/web/body.js';
import { R, TALL, WIDE } from '../../backend/stage/web/blocking.js';
import { captions, clearing, Entrance, filmed, FPS, HIGH, readEnsemble, Score, settled, spotOn, staged, Troupe, worn } from '../../backend/stage/web/ensemble.js';
import { STEP } from '../../backend/stage/web/moves.js';
import { lens, Way } from '../../backend/stage/web/way.js';
import { contact, Rehearsal } from './rehearsal.mjs';

const FRAMES = 300, CUTS = [90, 180]; // the third shot begins at six seconds
const text = (bytes) => Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString('base64');
const near = (a, b, most, what) => a.forEach((v, k) => assert.ok(Math.abs(v - b[k]) <= most, `${what}: ${a} is not ${b}`));

/** One arm goes up and down, each at a height of its own. */
function dance(i) {
  const out = new Int8Array(FRAMES * SIZE);
  for (let f = 0; f < FRAMES; f++) pose({ handL: [-0.6, 0.8 - 0.17 * i + 0.1 * Math.sin(f / 9), 0.2] }).forEach((v, k) => (out[f * SIZE + k] = Math.round(Math.max(-127, Math.min(127, v / STEP[k])))));
  return text(out);
}
const every = (make) => Array.from({ length: FRAMES }, (_, f) => make(f));
const shotOf = (f) => CUTS.filter((c) => f >= c).length;
const turned = (a) => a - 360 * Math.round(a / 360);
const dancing = (members) => members.flatMap((m) => m.on.map(([from, till]) => ({ role: 'dance', members: [m.id], from, till })));
const MEMBERS = Array.from({ length: 9 }, (_, i) => ({ id: `m${i}`, shoe: '#20c0a0', accent: '#d05080', table: dance(i),
  on: i < 2 ? [[0, FRAMES]] : i < 8 ? [[90, 240]] : [[100, 240]], // the ninth comes in the middle of a shot
  root: every((f) => [i - 4 + (f >= 90 ? 0.5 : 0), -0.2 * i]) }));
const NINE = {
  version: 1, recording: 'song-1', edition: 'e1', frames: FRAMES, fps: FPS, members: MEMBERS,
  camera: { rail: every((f) => [[0, turned(170 + (f - 90) / 4), 90][shotOf(f)], 0, 0, 6]), shot: every(shotOf), aim: every(() => [0, 0.6, 0]) },
  roles: [{ role: 'vocal', members: ['m1', 'm3'], from: 90, till: 180 }, { role: 'centre', members: ['m0'], from: 0, till: FRAMES }, ...dancing(MEMBERS)],
};
/** All of them on at the same times. */
const staying = (...ranges) => (e) => {
  for (const m of e.members) m.on = ranges;
  e.roles = dancing(e.members);
};
const read = (change = () => {}, id = 'song-1') => {
  const raw = structuredClone(NINE), said = [];
  change(raw);
  return [readEnsemble(raw, id, (why) => said.push(why)), said];
};

// ---- what is not whole is none
const [score, nothing] = read();
assert.ok(score, nothing.join());
const again = (change) => {
  const raw = structuredClone(NINE);
  change(raw);
  return score.same(raw, 'song-1');
};
assert.ok(again(() => {}) && !score.same(NINE, 'song-2') && !score.same(undefined, undefined));
assert.ok(!again((e) => { e.edition = 'e2'; }) && !again((e) => { e.members[4].table = e.members[3].table; }) && !again((e) => { e.camera.rail[7][0] = 1; }), 'other steps under the old name are not read');
const spoilt = {
  'another version': (e) => { e.version = 2; }, 'no edition': (e) => { delete e.edition; }, 'another clock': (e) => { e.fps = 25; }, 'a frame too few': (e) => { e.frames--; },
  'one dancer': (e) => { e.members.length = 1; }, 'the same one twice': (e) => { e.members[1].id = 'm0'; }, 'only one ever on': (e) => { for (const m of e.members.slice(1)) m.on = []; },
  'no colour': (e) => { e.members[2].shoe = 'red'; }, 'on twice at once': (e) => { e.members[2].on = [[0, 50], [40, 60]]; }, 'on after the end': (e) => { e.members[2].on = [[0, FRAMES + 1]]; },
  'half a table': (e) => { e.members[3].table = e.members[3].table.slice(0, 400); }, 'no table': (e) => { e.members[3].table = '***'; }, 'a table of nothing': (e) => { e.members[3].table = text(new Int8Array(FRAMES * SIZE)); },
  'a place that is no number': (e) => { e.members[4].root[7][0] = null; }, 'fingers beyond the scale': (e) => { e.members[4].fingers = text(new Uint8Array(FRAMES * 12).fill(10)); }, 'half the joints': (e) => { e.members[4].bends = text(new Uint8Array(30)); },
  'no camera': (e) => { delete e.camera; }, 'a camera in the point it looks at': (e) => { e.camera.rail[5][3] = 0; }, 'half a shot': (e) => { e.camera.shot[5] = 0.5; }, 'an aim too few': (e) => { e.camera.aim.pop(); },
  'a role of a stranger': (e) => { e.roles[0].members.push('m99'); }, 'no roles': (e) => { delete e.roles; }, 'a role nobody knows': (e) => { e.roles[0].role = 'singer'; },
  'a voice of nobody': (e) => { e.roles[0].members = []; }, 'a singer named twice': (e) => { e.roles[0].members.push('m1'); }, 'a centre who is off': (e) => { e.roles[1].members = ['m4']; },
  'two centres at once': (e) => { e.roles.push({ role: 'centre', members: ['m1'], from: 10, till: 20 }); }, 'one without a dance': (e) => { e.roles = e.roles.filter((r) => r.role !== 'dance' || r.members[0] !== 'm5'); },
};
for (const [what, change] of Object.entries(spoilt)) {
  const [made, said] = read(change);
  assert.equal(made, null, `played although there is ${what}`);
  assert.equal(said.length, 1, what);
}
assert.equal(read(undefined, 'song-2')[0], null, 'the dance of another recording');
assert.equal(readEnsemble(null, 'song-1', () => {}), null);
assert.ok(read((e) => { e.roles[0] = { role: 'vocal', members: ['m8'], from: 0, till: 60 }; })[0], 'a voice needs nobody on the stage');

// ---- each its own dance, and between two rows on the way from one to the other
const arm = (i, f) => [...score.pose(i, 0, f, new Float32Array(SIZE)).subarray(AT.upperL, AT.upperL + 3)];
for (let i = 0; i < 9; i++) {
  const goal = pose({ handL: [-0.6, 0.8 - 0.17 * i + 0.1 * Math.sin(120 / 9), 0.2] });
  const actual = score.pose(i, 0, 120, new Float32Array(SIZE));
  near(actual.subarray(AT.upperL, AT.handL), goal.subarray(AT.upperL, AT.handL), 0.005, `m${i} follows its own shoulder and elbow`);
}
near(arm(1, 120), [...pose({ handL: [-0.6, 0.63 + 0.1 * Math.sin(120 / 9), 0.2] }).subarray(AT.upperL, AT.upperL + 3)], 0.01, 'a row of the table');
near(arm(1, 120.5), arm(1, 120).map((v, k) => (v + arm(1, 121)[k]) / 2), 0.01, 'between two rows');

// ---- two, nine, two
const cast = (f) => score.members.filter((_, i) => score.range(i, f) >= 0).length;
assert.deepEqual([0, 89.9, 90, 100, 239.9, 240, 299].map(cast), [2, 2, 8, 9, 9, 2, 2]);
assert.equal(score.range(2, 90), 0, 'an entrance on a cut');
assert.deepEqual([99.99, 100, 239.99, 240].map((f) => score.range(8, f)), [-1, 0, 0, -1], 'the first and last frames of an entrance within a shot');
const place = (i, f) => [...score.root(i, 0, f, new Float64Array(2))];
near(place(0, 89.9), [-4, 0], 1e-9, 'before a cut nobody runs to where he is after it');
near(place(0, 90), [-3.5, 0], 1e-9, 'after the cut');
assert.equal(new Set(worn(NINE.members.map((m) => m.id))).size, 9, 'two wear the same');
assert.deepEqual([score.voices(0), score.voices(120), score.voices(180)], [0, 0b1010, 0]);

// ---- fingers of which some are not seen
const seen = new Uint8Array(FRAMES * 30).fill(255);
for (let f = 0; f < FRAMES; f++) seen.set([254, f % 2 ? 255 : 127], f * 30);
const bends = read((e) => { e.members[0].bends = text(seen); })[0].bends(0, 0, 10.5, new Float32Array(30));
near([...bends.subarray(0, 3)], [1, 0.5, -1], 1e-6, 'a joint that is missing in one row');

// ---- the camera, wound to and fro
const film = (f) => { const c = score.camera(f); return [c.yaw, c.elevation, c.roll, c.range, ...c.aim, c.shot]; };
const times = [10, 89.99, 90, 130.25, 170.5, 179.99, 180, 299];
const first = times.map(film);
for (const k of [5, 0, 7, 2, 6, 1, 4, 3]) assert.deepEqual(film(times[k]), first[k], 'another camera after winding');
assert.ok(Math.abs(first[1][0]) < 1e-9 && Math.abs(turned(first[2][0] - 170)) < 1e-9 && Math.abs(turned(first[6][0] - 90)) < 1e-9, 'a cut is a cut');
for (let f = 90.5; f < 179; f += 0.5) assert.ok(Math.abs(film(f)[0] - film(f - 0.5)[0]) < 0.2, `it goes the long way round at ${f}`);

const stage = staged(10, 0, 5, 0); // its front looks along x of the scene
const at = (yaw, elevation = 0, roll = 0) => filmed({ yaw, elevation, roll, range: 6, aim: [0, 0.6, 0] }, stage);
near(at(0).eye, [10 + 6 * HIGH, 0.6 * HIGH, 5], 1e-9, 'from the front');
near(at(90).eye, [10, 0.6 * HIGH, 5 - 6 * HIGH], 1e-9, 'from the side of +x');
const right = ({ look, up }) => [look[1] * up[2] - look[2] * up[1], look[2] * up[0] - look[0] * up[2], look[0] * up[1] - look[1] * up[0]];
const [x, z] = spotOn(stage, 1, 0);
assert.ok((x - 10) * right(at(0))[0] + (z - 5) * right(at(0))[2] > 0.99 * HIGH, '+x is on the right of whoever looks from the front');
assert.ok(at(0, 30).look[1] < -0.49 && at(0, 30).eye[1] > 3 * HIGH, 'from above it looks down');
assert.ok(at(0, 0, 20).up[2] * right(at(0))[2] > 0.3, 'it leans to its right');
assert.ok(at(0, -60).eye[1] > 0, 'no lens is under the ground');

// ---- a narrow screen: the lens goes back once for a shot, and nothing else of the camera changes
const [WIDER, NARROW] = [lens(1600, 900), lens(420, 560)];
/** One shot of nine in a row, all the time. */
const row = (rail, aim = [0, 0.6, 0], more = () => {}) => read((e) => {
  staying([0, FRAMES])(e);
  e.members.forEach((m, i) => { m.root = every(() => [(i - 4) * 0.9, -0.1 * i]); });
  e.camera = { rail: every(rail), shot: every(() => 0), aim: every(() => aim) };
  more(e);
})[0];
const swing = row((f) => [f / 30 - 5, 0, 0, 6]), back = swing.back(0, NARROW);
assert.equal(swing.back(0, WIDER), 0, 'where there is room the camera is the planned one');
assert.ok(back > 1);
assert.equal(swing.back(0, NARROW), back, 'another distance after the phone was opened and folded');
for (let f = 0; f < FRAMES; f++) {
  const planned = filmed(swing.camera(f), stage), cam = filmed(swing.camera(f), stage, back), side = right(cam);
  assert.deepEqual([cam.look, cam.up], [planned.look, planned.up]);
  near(cam.eye, planned.eye.map((v, c) => v - planned.look[c] * back * HIGH), 1e-9, 'the same way back in every frame');
  for (let i = 0; i < 9; i++) {
    const [px, pz] = spotOn(stage, ...swing.root(i, 0, f, new Float64Array(2)));
    for (const u of [-WIDE * R, WIDE * R]) for (const y of [0, TALL * R]) {
      const d = [px + u * side[0] - cam.eye[0], y - cam.eye[1], pz + u * side[2] - cam.eye[2]];
      const [h, v, deep] = [side, cam.up, cam.look].map((a) => a.reduce((s, q, c) => s + q * d[c], 0));
      assert.ok(Math.abs(h) < NARROW.tx * deep && Math.abs(v) < NARROW.ty * deep, `m${i} is cut off at ${f}`);
    }
  }
}
assert.equal(row(() => [0, 0, 0, 1], [0, 0.6, -0.4]).back(0, NARROW), 0, 'a close-up stays one');
assert.equal(row(() => [0, 0, 0, 6], undefined, (e) => e.roles.push({ role: 'camera', members: ['m4'], from: 0, till: FRAMES })).back(0, NARROW), 0, 'only who is named has to be whole');
const low = row(() => [0, -4, 0, 5]), lower = low.back(0, NARROW), [from, to] = [0, lower].map((b) => filmed(low.camera(0), stage, b));
assert.ok(lower > 0 && from.look[1] > 0);
assert.deepEqual([to.look, to.eye[1]], [from.look, from.eye[1]], 'a look upwards does not lead into the ground');

// ---- what the worker is told of them
const sent = Score.of(structuredClone(score.route()));
assert.deepEqual(sent.camera(120.5), score.camera(120.5));
assert.deepEqual(sent.root(3, 0, 130.5, []), score.root(3, 0, 130.5, []));
assert.deepEqual(CUTS.map((_, k) => sent.back(k, NARROW)), CUTS.map((_, k) => score.back(k, NARROW)));
assert.ok(sent.members.every((m) => !m.table && !m.bends && !m.tips) && !sent.raw, 'the dances stay on the page');

// ---- nothing stands on their way or before them
const part = (w, h, d) => ({ kind: 'block', matter: 'wood', x: 0, y: 0, z: 0, w, h, d });
const place3 = { k: 0, t: 0, end: 10, own: { forms: {}, matters: { wood: { glow: 0 } } } };
const wayOf = (l, s) => Object.assign(Object.create(Way.prototype), { duration: 10, lens: l, scenes: [s], seed: 3, lines: [] });
const still = row(() => [0, 0, 0, 6]);
const [onWide, onNarrow] = [WIDER, NARROW].map((l) => clearing(still, wayOf(l, place3), place3, stage));
const thing = (px, pz, [w, h, d] = [0.6, 2, 0.6], more = {}) => ({ name: 'thing', parts: [part(w, h, d)], x: px, y: 0, z: pz, yaw: 0, size: 1, seed: 1, ...more });
assert.equal(onWide(thing(14, 5)), false, 'before the middle of them');
assert.equal(onWide(thing(14, 7.5, [0.05, 3, 0.05])), false, 'a thin pole before a hand');
assert.equal(onWide(thing(10, 9.5)), false, 'where one of them stands');
assert.equal(onWide(thing(4, 5)), true, 'behind them');
assert.equal(onWide(thing(14, 25)), true, 'beside the picture');
assert.equal(onWide(thing(14, 5, [3, 0.02, 3])), true, 'a stripe on the ground');
assert.equal(onWide(thing(14, 5, [0.4, 0.3, 6], { y: 3 })), true, 'a beam over their heads');
assert.equal(onWide(thing(14, 9.2, [0.2, 4, 0.2])), true);
assert.equal(onWide(thing(14, 9.2, [0.2, 4, 0.2], { moves: { kind: 'toppling' } })), false, 'it would fall before them');
assert.equal(onWide(thing(20, 5)), true, 'behind the planned lens');
assert.equal(onNarrow(thing(20, 5)), false, 'but before the one that went back');

const table = (v) => Float64Array.from({ length: 301 * v.length }, (_, i) => v[i % v.length]);
const street = { ...place3, n: 300, pad: 0, boards: [], long: 18, side: 1, points: Array.from({ length: 73 }, (_, i) => [18 - i / 4, 5]),
  she: table([10, 0, 5, R, 0]), at: table([17, 1.6, 5]), looks: table([-1, 0, 0]), ups: table([0, 1, 0]), set: [{ form: 'post', how: 'both', every: 3, off: 2.4, size: 1 }] };
const props = { forms: { post: { r: 0.2, high: 2, parts: [part(0.3, 2, 0.3)] } }, matters: place3.own.matters, ground: { relief: 0 } };
const lane = wayOf(WIDER, street), free = clearing(still, lane, street, stage);
assert.ok(lane.things(street, props).some((it) => !free(it)), 'made for her alone something stands before them');
const kept = lane.things(street, props, free);
assert.ok(kept.length && kept.every(free), 'what is put for them leaves them free');

// ---- who sings, and what a rehearsal is told of the picture
const HER = { x: 384, y: 415, r: 92 }, mouths = new Map();
/** A drop without a face or a picture: only its body. */
const drop = (_, id) => {
  const body = new Body(), k = HER.r / 60;
  const v = { body, under: pose(), frameM: [k, 0, 0, k], pos: { ...HER }, color: [[1, 1, 1], [1, 1, 1], [1, 1, 1]], rim: null, how: { lips: { k: 0 } }, airborne: 0,
    wardrobe: { worn: [], prepare() {}, do() {} }, place() {},
    frame(t, dt, sig) {
      mouths.set(id, sig.lips.k);
      body.aim(v.under, v.act, v.dancer.spare(1, v.act));
      body.solve(0);
      body.project(v.frameM, HER.x, HER.y, v.act, dt, v.color, null, v.dancer.fingers, null);
    } };
  return v;
};
const troupe = new Troupe(score, { gl: new Proxy({}, { get: () => () => ({}) }), w: 768, crowd: new Set() }, drop, HER);
const rehearse = (t, l = { tx: 1.2, ty: 1.2 }) => {
  const cam = troupe.camera(t, stage, l), side = right(cam), rows = [side.map((v) => v / l.tx), cam.up.map((v) => v / l.ty), cam.look, cam.look];
  const view = [0, 1, 2].flatMap((c) => rows.map((r) => r[c])).concat(rows.map((r) => -r.reduce((a, v, c) => a + v * cam.eye[c], 0))); // as Space.aim()
  const layer = { cam, right: side, view };
  troupe.move({ t, dt: 1 / 30, clock: t, sig: { lips: { k: 1 }, line: 0, voice: 0, mic: 0 }, step: 0, stage, layer, lens: { ...l, shift: 0 }, points: 400 });
  for (const p of troupe.here) {
    p.painted = true;
    troupe.lay(p, { at: [p.x, p.y + R, p.z], x: side, y: [0, 1, 0], mine: { x: p.x, y: p.y + R, z: p.z }, axes: [side, [0, 1, 0]] }, { sun: [0.5, 1, 0.2], strong: 1 });
  }
  return troupe.state(layer, 800, 800);
};
const told = rehearse(1);
assert.deepEqual([...mouths.values()], [0, 0], 'somebody sings where nobody is named');
near([told.camera.yaw, told.camera.elevation, told.camera.roll, told.camera.range], [0, 0, 0, 6], 1e-6, 'the camera as it stood');
near([...told.camera.aim, told.camera.safety], [0, 0.6, 0, 0], 1e-6, 'and what it looked at');
const [one] = told.cast;
near(one.root, [-4, 0], 1e-6, 'where it stood');
assert.ok(['back', 'waist', 'handL', 'tipR', 'footL', 'toeR'].every((n) => one.screen[n].every(Number.isFinite)));
near([Math.min(one.feet[0][1], one.feet[1][1])], [0], 1e-4, 'the lower sole is on the floor');
for (const s of ['L', 'R']) {
  const palm = one.screen[`tip${s}`];
  assert.equal(one.fingers[s].length, 5);
  assert.ok(one.fingers[s].every(([a, b]) => Math.hypot(a - palm[0], b - palm[1]) < 0.6 * one.screen.head[2]), 'a finger ends at its own hand');
}
const folded = rehearse(1, NARROW);
assert.ok(folded.camera.range > 6.5, 'the range is the one that was drawn, not the planned one');
near([folded.camera.range - folded.camera.safety, folded.camera.yaw, folded.camera.elevation, ...folded.camera.aim], [6, 0, 0, 0, 0.6, 0], 1e-6, 'it only went back');
const whole = folded.cast.filter((p) => p.seen);
assert.equal(whole.length, 2);
for (const p of whole) for (const n of ['head', 'tipL', 'tipR', 'footL', 'footR', 'toeL', 'toeR']) {
  const [a, b, r] = p.screen[n];
  assert.ok(a - r > 0 && a + r < 800 && b - r > 0 && b + r < 800, `${n} of ${p.id} is cut off`);
}
const sung = rehearse(4);
assert.equal(sung.cast.filter((p) => p.seen).length, 9);
assert.deepEqual([...mouths].filter(([, k]) => k).map(([id]) => id), ['m1', 'm3'], 'only those who sing move their lips');

// ---- a scene gives way at a cut that is near
assert.deepEqual([score.near(3.5), score.near(5.2), score.near(9.5)], [3, 6, 9.5]);

// ---- when they come, and when she is alone
const late = new Entrance(score);
assert.ok(late.due(4) && late.due(4.02) && late.due(4.04), 'in the middle of a shot they wait');
const soon = new Entrance(score);
assert.equal(soon.due(0), null, 'at the beginning they are there');
soon.due(0.02);
assert.equal(soon.due(7), null, 'and wherever one winds to');
const waits = new Entrance(score);
for (let t = 5.5; t < 5.99; t += 0.02) assert.ok(waits.due(t));
assert.equal(waits.due(6.001), null, 'they come with the cut');
const [short] = read(staying([90, 180]));
const gone = new Entrance(short, 0);
assert.deepEqual([1, 3.5, 6.5].map((t) => gone.due(t) === null), [false, true, false], 'without them she dances herself');
assert.ok(read(staying([0, 90], [120, FRAMES]))[0].active(3.5), 'a stage that is empty for a second stays theirs');

// ---- a scene without room is hers
const way = { duration: 10, lens: WIDER, read: (s, key) => (key === 'she' ? [2, 0, 3, R, 0] : [9, 1.6, 3]) };
const scene = { t: 0, end: 10, own: { forms: {}, matters: {} } };
const there = settled(score, way, scene, () => 0.25);
assert.ok(there.fits && there.y === 0.25);
assert.equal(settled(score, way, { ...scene, small: 4, round: 2, middle: [2, 3] }, () => 0).fits, false, 'nine on the top of a thing');

// ---- the words, one line at a time, and the boards of the take as they were
const boards = [{ n: 0, t0: 1, t1: 3, shown: 0 }, { n: 1, t0: 2.9, t1: 5, shown: 0 }, { n: 2, t0: 8, t1: 9, shown: 0 }, { n: 9, t0: 4, t1: 5, call: true }];
const before = structuredClone(boards), lines = captions(boards);
assert.deepEqual(boards, before);
assert.deepEqual(lines.map((b) => b.n), [0, 1, 2]);
lines.forEach((b, k) => assert.ok(b.shown <= b.t0 && b.till > b.t0 && (!k || b.shown >= lines[k - 1].till), `line ${b.n} stands with another`));

// ---- before a cut nobody has begun the pose or the fingers that come after it
{
  const after = (width, v) => text(new Uint8Array(FRAMES * width).fill(v, 90 * width));
  const [s] = read((e) => {
    const [m, other] = [e.members[0], e.members[7]].map((q) => new Int8Array(Buffer.from(q.table, 'base64')));
    m.set(other.subarray(90 * SIZE), 90 * SIZE);
    Object.assign(e.members[0], { table: text(m), fingers: after(12, 9), bends: after(30, 254) });
  });
  for (const [what, size] of [['pose', SIZE], ['tips', 12], ['bends', 30]]) {
    const [last, late, next] = [89, 89.5, 90].map((f) => [...s[what](0, 0, f, new Float32Array(size))]);
    assert.deepEqual(late, last, `${what}: mixed across a cut`);
    assert.notDeepEqual(next, last, what);
  }
}

// ---- a rehearsal keeps the feet of every screen, also where another one shows them as far from the floor
{
  const still = (x) => [x, 0, 0], put = [...Array(8).fill(still(0)), ...Array(8).fill(still(0.5))];
  const cutAt = (c) => put.map((_, f) => (f < c ? 0 : 1));
  assert.deepEqual(contact(put, cutAt(8)), put.map(() => true), 'put elsewhere at a cut it goes on standing');
  assert.deepEqual(contact(put.slice(5), cutAt(3).slice(0, 11)), Array(11).fill(true), 'it came down just before the cut');
  assert.deepEqual(contact(put.slice(5)).slice(0, 4), [false, false, false, true], 'without a cut it was moved');
  assert.ok(contact(put.map((_, f) => still(0.1 * f)), cutAt(8)).every((v) => !v), 'a foot that travels does not stand at a cut');

  const SCREENS = ['475x751', '751x475', '821x1088', '1088x821'], N = 120;
  const tables = MEMBERS.map((m) => new Int8Array(Buffer.from(m.table, 'base64')));
  const rehearsal = new Rehearsal(NINE, N, new Set(['m0']));
  const slid = (view, f) => (f >= 90 ? 0.5 : view === SCREENS[1] ? 0.0015 * Math.min(f, 29) : 0);
  for (const view of SCREENS) for (let f = 0; f < N; f++) {
    const cast = MEMBERS.map((m, i) => {
      if (!m.on.some(([a, b]) => f >= a && f < b)) return null;
      if (i === 1 && view === SCREENS[2] && f >= 10 && f < 20) return { root: m.root[f] }; // on the stage, but beside this picture
      return { root: m.root[f], bones: [...tables[i].subarray(f * SIZE + 4, (f + 1) * SIZE)], feet: [still(slid(view, f)), still(0.2)], wave: [0, 0, 0, 0], framing: [0.5, 0.5, 0.5], clear: {}, focus: true };
    });
    rehearsal.add(view, f, { camera: [...NINE.camera.rail[f], ...NINE.camera.aim[f]], shot: shotOf(f), cast });
  }
  const { actors, gaps } = rehearsal.finish(SCREENS, []);
  const { m0, m1, m2 } = actors, feet = (view) => m0.views[view].feet.map(([[x]]) => x);
  assert.deepEqual(Object.keys(m0.views), SCREENS);
  for (const view of SCREENS) assert.deepEqual(feet(view), Array.from({ length: N }, (_, f) => slid(view, f)), `${view}: the feet of another screen`);
  assert.ok(SCREENS.every((view) => m0.views[view].planted.every(([l, r]) => l && r)), 'they stand all the time, over the cut as well');
  assert.deepEqual([9, 10, 19, 20].map((f) => m1.views[SCREENS[2]].seen[f]), [true, false, false, true]);
  assert.ok(m1.views[SCREENS[0]].seen.every(Boolean) && !gaps.length, 'another screen has shown it');
  assert.ok(!m2.views[SCREENS[0]].seen[89] && m2.views[SCREENS[0]].seen[90]);
  assert.ok([m0, m1, m2].every((a) => ['root', 'bones', 'wave'].every((k) => a[k].flat(2).every(Number.isFinite)) && SCREENS.every((v) => a.views[v].feet.flat(2).every(Number.isFinite))), 'numbers also for who is off');
}
console.log('the group is staged');
