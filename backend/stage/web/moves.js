// The notation in which a move is written down: what hands, feet and hips do on which count. A move is a list of [count, what];
// between two counts she goes the way its `ease` says. Sides are seen from the front, and outwards is positive for both, so
// that a phrase and its mirror read the same. The moves of dance/dances.json are in it, and a model that has a move of
// its own in mind writes it the same way, which can say nothing that her body cannot do.
import { mirror, pose, SIZE } from './body.js';

export const L = (x, y, z = 0.1, elbow = 0.7) => ({ handL: [-x, y, z], elbowL: elbow });
export const R = (x, y, z = 0.1, elbow = 0.7) => ({ handR: [x, y, z], elbowR: elbow });
export const both = (x, y, z, elbow) => ({ ...L(x, y, z, elbow), ...R(x, y, z, elbow) });
/** A foot: outwards, over the ground, forwards; where its knee points. */
export const l = (x, up = 0, z = 0, knee = 0.45) => ({ footL: [-x, up, z], kneeL: knee });
export const r = (x, up = 0, z = 0, knee = 0.45) => ({ footR: [x, up, z], kneeR: knee });
export const feet = (x, z = 0, knee = 0.45) => ({ ...l(x, 0, z, knee), ...r(x, 0, z, knee) });
export const hips = (x, down = 0, z = 0) => ({ hips: [x, down, z] });

export const KEYS = 4; // poses per count
const BASE = { hips: [0, 3, 0], go: [0, 0], lift: 0, turn: 0, lean: 0, side: 0, twist: 0, pelvis: [0, 0], ribs: [0, 0], shrug: [0, 0], head: [0, 0, 0],
  ...both(0.3, 0.8, 0.15), ...feet(0.24), toeL: null, toeR: null, palmL: null, palmR: null };

const between = (a, b, t) => (Array.isArray(a) && Array.isArray(b) ? a.map((v, i) => v + (b[i] - v) * t) : typeof a === 'number' ? a + (b - a) * t : t < 0.5 ? a : b);
const curve = { // how far she is at a part of the way
  smooth: (t) => t * t * (3 - 2 * t),
  snap: (t) => (t < 0.4 ? 0 : ((x) => x * x * (3 - 2 * x))((t - 0.4) / 0.6)), // waits, then goes, and is there on the count
hit: (t) => (t < 0.5 ? -0.1 * Math.sin(2 * Math.PI * t) : ((t - 0.5) * 2) ** 2), // draws back, and strikes on the count
  even: (t) => t,
};

/** All poses of a move, KEYS per count and the one it arrives at.
 *  `bounce` [units, how often per count]: she is lowest on the count, highest with less than 0. `sway` [units, counts from side to side], `nod` radians. */
export function rows({ counts, keys, base = {}, ease = 'smooth', bounce, sway, nod = 0, flip = false }) {
  const start = { ...BASE, ...base };
  let now = start;
  const at = keys.map(([c, what]) => [c, (now = what.fresh ? { ...start, ...what } : { ...now, ...what })]);
  const half = flip ? counts / 2 : counts; // the second half is the mirror of the first
  if (at[0][0] > 0) at.unshift([0, start]);
  const whole = 2 * Math.PI;
  const round = (first, last) => ({ ...first, turn: first.turn + whole * Math.round((last.turn - first.turn) / whole), side: first.side + whole * Math.round((last.side - first.side) / whole) }); // she never unwinds
  const poseAt = (count) => {
    let i = at.length - 1;
    while (i > 0 && at[i][0] > count) i--;
    const [c0, a] = at[i];
    const [c1, b] = at[i + 1] ?? [half, flip ? null : round(at[0][1], a)];
    const t = c1 > c0 ? (count - c0) / (c1 - c0) : 0;
    const k = curve[(b ?? a).ease ?? ease](t);
    const one = (s) => {
      const spec = { ...s, hips: [...s.hips] };
      if (bounce) spec.hips[1] += Math.abs(bounce[0]) * (0.5 + Math.sign(bounce[0]) * 0.5 * Math.cos(2 * Math.PI * count * bounce[1]));
      if (sway) spec.hips[0] += sway[0] * Math.cos((Math.PI * count) / sway[1]);
      if (nod) spec.head = [s.head[0], s.head[1] + nod * Math.cos(2 * Math.PI * count), s.head[2]];
      for (const n of ['toeL', 'toeR', 'palmL', 'palmR']) spec[n] ??= undefined;
      return spec;
    };
    if (b) return pose(one(Object.fromEntries(Object.keys(a).map((n) => [n, between(a[n], b[n] ?? a[n], k)]))));
    const p = pose(one(a)), q = mirror(pose(one(at[0][1]))); // into the mirror
    return p.map((v, n) => v + (q[n] - v) * k);
  };
  const out = [];
  for (let i = 0; i <= counts * KEYS; i++) {
    const c = i / KEYS;
    out.push(flip && c >= half ? (c === counts ? poseAt(0) : mirror(poseAt(c - half))) : c === counts ? poseAt(0) : poseAt(c));
  }
  if (keys.at(-1)[1].stay) out[out.length - 1] = poseAt(half); // it ends where it has come to
  return out;
}


// ------------------------------------------------------------------ as text

const DEG = Math.PI / 180;
const FIELD = { // word -> how many numbers, the most each may be, and what they are
  L: [[1, 1, 1, 2], ([x, y, z = 0.1, e = 0.7]) => L(x, y, z, e)], R: [[1, 1, 1, 2], ([x, y, z = 0.1, e = 0.7]) => R(x, y, z, e)],
  B: [[1, 1, 1, 2], ([x, y, z = 0.1, e = 0.7]) => both(x, y, z, e)],
  l: [[1.2, 1.2, 1, 1], ([x, up = 0, z = 0, k = 0.45]) => l(x, Math.max(0, up), z, k)], r: [[1.2, 1.2, 1, 1], ([x, up = 0, z = 0, k = 0.45]) => r(x, Math.max(0, up), z, k)],
  F: [[1.2, 1, 1], ([x, z = 0, k = 0.45]) => feet(x, z, k)],
  hips: [[60, 60, 40], ([x, down = 0, z = 0]) => hips(x, down, z)], go: [[60, 40], ([x, z = 0]) => ({ go: [x, z] })], lift: [[45], ([v]) => ({ lift: Math.max(0, v) })],
  turn: [[1080], ([v]) => ({ turn: v * DEG })], lean: [[80], ([v]) => ({ lean: v * DEG })], side: [[360], ([v]) => ({ side: v * DEG })], twist: [[80], ([v]) => ({ twist: v * DEG })],
  head: [[90, 60, 45], ([y, n = 0, t = 0]) => ({ head: [y * DEG, n * DEG, t * DEG] })], ribs: [[14, 14], ([x, z = 0]) => ({ ribs: [x, z] })],
  pelvis: [[45, 45], ([f, s = 0]) => ({ pelvis: [f * DEG, s * DEG] })], shrug: [[14, 14], ([a, b = a]) => ({ shrug: [a, b] })],
};
/** A move from a line like `8 flip bounce4 hit | 0 B.9,-.3 hips0,8 | 2 R.5,-.85 L0,.55 turn90 | 3 ...`. Null when it says nothing. */
export function read(text) {
  const [head, ...parts] = String(text).split('|');
  const counts = [1, 2, 3, 4, 6, 8].find((n) => n === parseInt(head, 10)) ?? 8;
  const keys = [];
  for (const part of parts.slice(0, 33)) {
    const [, at, rest] = /^\s*([\d.]+)(.*)$/s.exec(part) ?? [];
    const what = {};
    for (const [, name, list] of (rest ?? '').matchAll(/([A-Za-z]+):?\s*(-?[\d.]+(?:\s*,\s*-?[\d.]+)*)/g)) {
      const [most, make] = FIELD[name] ?? [];
      const numbers = list.split(',').map(Number);
      if (make && numbers.every(Number.isFinite)) Object.assign(what, make(numbers.slice(0, most.length).map((v, i) => Math.min(most[i], Math.max(-most[i], v)))));
    }
    if (Number(at) >= 0 && Number(at) < counts && Object.keys(what).length) keys.push([Number(at), what]);
  }
  if (!keys.length) return null;
  keys.sort((a, b) => a[0] - b[0]);
  const number = (name) => Number(new RegExp(`${name}:?\\s*(-?[\\d.]+)`).exec(head)?.[1]) || 0;
  const flip = /flip/.test(head) && counts > 1 && keys.at(-1)[0] < counts / 2;
  const bounce = Math.min(14, Math.max(-14, number('bounce')));
  const often = Math.min(4, Number(/bounce:?\s*-?[\d.]+x([\d.]+)/.exec(head)?.[1]) || 1);
  return { counts, keys, flip, ease: Object.keys(curve).find((n) => head.includes(n)) ?? 'smooth', ...(bounce && { bounce: [bounce, often] }), nod: Math.min(0.5, Math.abs(number('nod')) * DEG) };
}

/** What one step of a stored byte means, as in tools/dance/motion.py. */
export const STEP = Float32Array.from({ length: SIZE }, (_, i) => (i < 3 ? 0.75 : i === 3 ? 0.02 : 1 / 127));
/** The table of a move: one byte per number. */
export function table(move) {
  const list = rows(move);
  const out = new Int8Array(list.length * SIZE);
  list.forEach((p, n) => p.forEach((v, i) => { out[n * SIZE + i] = Math.max(-127, Math.min(127, Math.round(v / STEP[i]))); }));
  return out;
}
