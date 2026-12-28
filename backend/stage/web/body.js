// How her body moves: what a pose is, how poses are mixed, and what shape the drop takes from one.
//
// She is a drop of liquid with a face, and dances as that. A pose is written for a dancer with hips, chest, head, arms and
// legs, because that is what dances are made of; such a dancer is reckoned along, unseen, and the drop takes from her where
// the weight is: how the spine bends and leans, what the hips and the chest do apart from each other, how deep she sinks, how
// wide she stands, how far the arms open. While a song plays her arms and legs are seen, too; at other times only where a moment asks for them.
//
// Space: the units of the cue language (the drop has a radius of 60), x to the right of the screen, y down, z towards the
// viewer. L and R are the left and right of the screen while she faces us.
//
// A pose is a flat Float32Array of SIZE numbers: where she is, and a direction for every bone. Directions and not angles,
// because they can be mixed; lengths are the dancer's, so a pose never stretches her. pose() makes one from hands and feet, for
// whoever writes poses by hand; the tables of the dances hold nothing else.
import { Clearance } from './clearance.js';

const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const lerp = (a, b, t) => a + (b - a) * t;
const smooth = (a, b, v) => {
  const x = clamp((v - a) / (b - a), 0, 1);
  return x * x * (3 - 2 * x);
};

// ------------------------------------------------------------------ poses

/** Where in a pose each thing begins. `x`: aside, `lift`: how high her lowest point is over the ground, `z`: towards us, `roll`:
 *  of the head. All others are directions. `hipL` to `hipR` is one line, as `shoulders` is. */
export const AT = { x: 0, lift: 1, z: 2, roll: 3 };
const DIRECTIONS = ['face', 'pelvis', 'chest', 'neck', 'shoulders', 'hips', 'upperL', 'foreL', 'handL', 'upperR', 'foreR', 'handR', 'thighL', 'shinL', 'footL', 'thighR', 'shinR', 'footR'];
DIRECTIONS.forEach((n, i) => { AT[n] = 4 + i * 3; });
export const SIZE = 4 + DIRECTIONS.length * 3;

/** Which part of a mixing weight every number of a pose listens to. */
export const PARTS = ['trunk', 'head', 'armL', 'armR', 'legs'];
const PART = new Uint8Array(SIZE);
for (const [part, names] of [[1, ['roll', 'face', 'neck']], [2, ['upperL', 'foreL', 'handL']], [3, ['upperR', 'foreR', 'handR']], [4, ['lift', 'hips', 'thighL', 'shinL', 'footL', 'thighR', 'shinR', 'footR']]])
  for (const n of names) for (let i = 0; i < (AT[n] < 4 ? 1 : 3); i++) PART[AT[n] + i] = part;

const UPPER = 35, FORE = 34, THIGH = 35, SHIN = 34; // the skeleton used by the motion tables
const ARM = UPPER + FORE, LEG = THIGH + SHIN;
const SPINE = 17.5; // hips to waist, and waist to neck
const SHOULDER = 17, HIP = 8.5;

const unit = (v) => {
  const l = Math.hypot(...v) || 1;
  return v.map((x) => x / l);
};
const turned = ([x, y, z], a) => [x * Math.cos(a) + z * Math.sin(a), y, z * Math.cos(a) - x * Math.sin(a)];
/** Two bones from a to b with the joint between them towards `pole`. */
function reach(a, b, l1, l2, pole) {
  let d = b.map((v, i) => v - a[i]);
  let l = Math.hypot(...d);
  const most = (l1 + l2) * 0.999;
  if (l < 1e-3) [d, l] = [[0, 1e-3, 0], 1e-3];
  const to = d.map((v) => v / l);
  l = clamp(l, Math.abs(l1 - l2) + 0.5, most);
  const dot = pole.reduce((s, v, i) => s + v * to[i], 0);
  let side = pole.map((v, i) => v - to[i] * dot);
  if (Math.hypot(...side) < 1e-3) side = [to[1], -to[0], 0.01];
  side = unit(side);
  const c = (l1 * l1 + l * l - l2 * l2) / (2 * l1 * l);
  const s = Math.sqrt(Math.max(0, 1 - c * c));
  const first = to.map((v, i) => v * c + side[i] * s);
  return [first, unit(to.map((v, i) => v * l - first[i] * l1))];
}

/** A pose from what one would tell a dancer.
 *  `hips` [aside, down, forward] in units: how far the hips are from standing straight in the middle; down bends the knees.
 *  `go` [aside, forward] where on the floor she is, feet and all.
 *  `lift` units over the ground, for jumps. `turn` radians around her axis, `lean` forward, `side` to the right, `twist` of the
 *  shoulders against the hips, `pelvis` [forward, to the right] tilt of the hips, `ribs` [aside, forward] units the chest is pushed out,
 *  `shrug` [L, R] units. `head` [yaw, nod down, tilt to the right].
 *  `handL/R` [x, y, z] from the shoulder in arm lengths; `elbowL/R` where the elbow points: 0 down, 1 out, 2 up, -1 in. `palmL/R` a direction.
 *  `footL/R` [x, height, z] on the ground in leg lengths; `kneeL/R` 0 forward, 1 out, -1 in; `toeL/R` a direction, else forward and out.
 *  Everything turns with `turn`. */
export function pose({ hips = [0, 0, 0], go = [0, 0], lift = 0, turn = 0, lean = 0, side = 0, twist = 0, pelvis = [0, 0], ribs = [0, 0], shrug = [0, 0], head = [0, 0, 0],
  handL = [-0.22, 0.9, 0.12], handR = [0.22, 0.9, 0.12], elbowL = 0.6, elbowR = 0.6, palmL, palmR,
  footL = [-0.2, 0, 0], footR = [0.2, 0, 0], kneeL = 0.35, kneeR = 0.35, toeL, toeR } = {}) {
  const P = new Float32Array(SIZE);
  const put = (name, v) => P.set(unit(v), AT[name]);
  P[AT.x] = hips[0] + go[0];
  P[AT.lift] = lift;
  P[AT.z] = hips[2] + go[1];
  P[AT.roll] = head[2];
  const up = (f, r) => [Math.sin(r) * Math.cos(f), -Math.cos(r) * Math.cos(f), Math.sin(f)];
  const low = up(pelvis[0], pelvis[1]);
  const high = up(lean, side);
  high[0] += ribs[0] / SPINE;
  high[2] += ribs[1] / SPINE;
  put('pelvis', turned(low, turn));
  put('chest', turned(unit(high), turn));
  const neck = up(lean * 0.5 + head[1] * 0.35, side * 0.5 + head[2] * 0.7);
  put('neck', turned(neck, turn));
  const yaw = turn + twist * 0.6 + head[0];
  put('face', [Math.sin(yaw) * Math.cos(head[1]), Math.sin(head[1]), Math.cos(yaw) * Math.cos(head[1])]);
  const line = turned([Math.cos(side), Math.sin(side) - (shrug[1] - shrug[0]) / (2 * SHOULDER), 0], turn + twist);
  put('shoulders', line);
  put('hips', turned([Math.cos(pelvis[1]), Math.sin(pelvis[1]), 0], turn));
  for (const [s, hand, elbow, palm] of [['L', handL, elbowL, palmL], ['R', handR, elbowR, palmR]]) {
    const o = s === 'L' ? -1 : 1;
    const a = (elbow * Math.PI) / 2;
    const [first, second] = reach([0, 0, 0], turned(hand.map((v) => v * ARM), turn), UPPER, FORE, turned([o * Math.sin(a), Math.cos(a), -0.35], turn));
    put(`upper${s}`, first);
    put(`fore${s}`, second);
    put(`hand${s}`, palm ? turned(palm, turn) : second);
  }
  const ground = LEG * 0.985; // from the hip joint to the ankle, standing
  for (const [s, foot, knee, toe] of [['L', footL, kneeL, toeL], ['R', footR, kneeR, toeR]]) {
    const o = s === 'L' ? -1 : 1;
    const joint = turned([o * HIP * Math.cos(pelvis[1]), o * HIP * Math.sin(pelvis[1]), 0], turn);
    const at = turned([foot[0] * LEG, 0, foot[2] * LEG], turn);
    const target = [at[0] - hips[0] - joint[0], ground - hips[1] - foot[1] * LEG - joint[1], at[2] - hips[2] - joint[2]];
    const a = (knee * Math.PI) / 2;
    const [first, second] = reach([0, 0, 0], target, THIGH, SHIN, turned([o * Math.sin(a), -0.15, Math.cos(a)], turn));
    put(`thigh${s}`, first);
    put(`shin${s}`, second);
    put(`foot${s}`, turned(toe ?? [o * (0.75 + knee * 0.3), 0.25 + clamp(foot[1] * 3, 0, 0.7), 0.7], turn));
  }
  return P;
}

export const PAIR = new Uint8Array(SIZE); // the number that takes this one's place in a mirror
export const SIGN = new Int8Array(SIZE).fill(1);
for (let i = 0; i < 4; i++) PAIR[i] = i;
for (const n of DIRECTIONS) {
  const m = n.replace(/[LR]$/, (s) => (s === 'L' ? 'R' : 'L'));
  const line = n === 'shoulders' || n === 'hips';
  for (let i = 0; i < 3; i++) {
    PAIR[AT[n] + i] = AT[m] + i;
    SIGN[AT[n] + i] = line ? (i ? -1 : 1) : i ? 1 : -1;
  }
}
SIGN[AT.x] = SIGN[AT.roll] = -1;
/** The same pose as in a mirror. */
export function mirror(P, out = new Float32Array(SIZE)) {
  for (let i = 0; i < SIZE; i++) out[i] = P[PAIR[i]] * SIGN[i];
  return out;
}

export const REST = pose();

// ------------------------------------------------------------------ hands

// How straight index, middle, ring and little finger and the thumb are, how far the fingers are spread, and how much the tips of thumb and index meet.
const HANDS = {
  open: [1, 1, 1, 1, 1, 0.6, 0], soft: [0.88, 0.8, 0.72, 0.64, 0.8, 0.3, 0], flat: [1, 1, 1, 1, 0.25, 0, 0],
  vee: [1, 1, 0, 0, 0, 0.9, 0], point: [1, 0, 0, 0, 0.45, 0.2, 0], gun: [1, 0, 0, 0, 1, 0.2, 0], thumb: [0, 0, 0, 0, 1, 0, 0],
  pinch: [0.64, 0.05, 0, 0, 0.4, 0, 1], grip: [0.3, 0.28, 0.27, 0.27, 0.32, 0, 0], fist: [0, 0, 0, 0, 0, 0, 0], mitt: [0.52, 0.47, 0.42, 0.36, 0.55, 0, 0],
};
/** The same seven from what was seen of a dancer: `tips` has thumb to little finger, and how near thumb and index are. */
const seen = (tips, a, k) => k < 4 ? tips[a + 1 + k] * (k ? 1 : 1 - 0.3 * tips[a + 5]) : k === 4 ? tips[a] * (1 - 0.6 * tips[a + 5])
  : k === 5 ? 0.5 * (1 - tips[a + 5] + Math.max(0, tips[a + 2] - tips[a + 3])) : tips[a + 5];
// Index to little finger: where the knuckle is, along the hand and towards the thumb, how the finger fans out, how long and how thick it is.
const FINGERS = [[5, 7.5, 0.36, 12.4, 3.25], [6, 2.6, 0.1, 14.2, 3.4], [5.3, -2.5, -0.14, 13, 3.25], [3.6, -7.1, -0.42, 10.2, 2.9]];
// Of its three phalanges: how much of the length each is, how far its joint turns in a fist and how late it begins to, and how thick its end is.
const PHALANX = [[0.43, 1.3, 1.25, 1.07], [0.32, 1.75, 0.9, 1], [0.25, 1.05, 1.3, 0.93]];
const THUMB = [7, 2.97, 2.43]; // from its root, which lays it against the other fingers, to its middle joint, to the last one, to its tip
const SLANT = 0.45; // the hand is seen a little from the side of the thumb, or a bent finger would only look shorter
const HAND = 1 + 4 * 3 + 2; // strokes: the palm, the phalanges of four fingers, those of the thumb

// ------------------------------------------------------------------ the drop

const SKIN = 60;
const EDGE = 32; // samples of the outline, evenly spaced around the ring in velody.js
const COS = Float32Array.from({ length: EDGE }, (_, i) => SKIN * Math.cos((i / EDGE) * 2 * Math.PI));
const SIN = Float32Array.from({ length: EDGE }, (_, i) => SKIN * Math.sin((i / EDGE) * 2 * Math.PI));
/** How far up the drop a height is, 0 at the bottom to 1 at the crown, softly at both ends. */
const along = (v) => 0.5 - (0.5 * v) / (1 + v ** 8) ** 0.125;
// What each of these points takes from the four places of her line, and from the two tilts.
const MIX = new Float32Array(EDGE * 6);
for (let i = 0; i < EDGE; i++) {
  const t = along(SIN[i] / SKIN), g = 1 - t;
  MIX.set([g * g * g, 3 * g * g * t, 3 * g * t * t, t * t * t, g, t], i * 6);
}
const soft = (v, most) => most * Math.tanh(v / most);

// What a detail adds to a pose: the four places of the spine, and seven joints a side. A joint turns by itself and carries what hangs on it.
const SWAY = 13; // units the line of her body goes aside at a place of the spine that is all the way out
const HIP_AT = along(44 / SKIN); // where her legs begin
const FINE = 4 + 2 * 7, DIGITS = 2 * 5 * 3;
const BENT = [2.2, 2.4, 1.1, 1.2, 1.8, 0.7, 0.8]; // radians that shoulder, elbow, wrist, hip, knee, ankle and toe go at most
/** A number of the detail `a` that lies with weight k over that of `b`; either may be missing. */
const laid = (a, b, i, k) => (a ? a[i] * k : 0) + (b ? b[i] * (1 - k) : 0);

// The dancer inside, in her own units.
const GHOST = ['hips', 'waist', 'chest', 'head', 'shoulderL', 'elbowL', 'handL', 'shoulderR', 'elbowR', 'handR', 'hipL', 'kneeL', 'footL', 'hipR', 'kneeR', 'footR'];
const G = Object.fromEntries(GHOST.map((n, i) => [n, i * 3]));
const BONE = [['hips', 'waist', 'pelvis', SPINE], ['waist', 'chest', 'chest', SPINE], ['chest', 'head', 'neck', 43], ['chest', 'shoulderL', 'shoulders', -SHOULDER], ['chest', 'shoulderR', 'shoulders', SHOULDER],
  ['hips', 'hipL', 'hips', -HIP], ['hips', 'hipR', 'hips', HIP], ...['L', 'R'].flatMap((s) => [[`shoulder${s}`, `elbow${s}`, `upper${s}`, UPPER], [`elbow${s}`, `hand${s}`, `fore${s}`, FORE],
    [`hip${s}`, `knee${s}`, `thigh${s}`, THIGH], [`knee${s}`, `foot${s}`, `shin${s}`, SHIN]])].map(([a, b, d, l]) => [G[a], G[b], AT[d], l]);
const LOUD = 1.4; // without limbs the body has to say it all
const TALL = { spine: 2 * SPINE + 43, legs: LEG * 0.985 + 3 };

const SIDES = ['L', 'R'].map((name, i) => ({
  name, sign: i ? 1 : -1, arm: [AT[`upper${name}`], AT[`fore${name}`], AT[`hand${name}`]],
  joints: [`shoulder${name}`, `elbow${name}`, `hand${name}`, `tip${name}`],
  thigh: AT[`thigh${name}`], shin: AT[`shin${name}`], toe: AT[`foot${name}`],
  leg: [`hip${name}`, `knee${name}`, `foot${name}`, `toe${name}`],
  bones: ['upper', 'fore', 'hand', 'thigh', 'shin', 'foot'].map((n) => AT[n + name]),
  shape: `shape${name}`, stick: `stick${name}`, scale: `scale${name}`,
}));
const LENGTH = [37, 35], RADIUS = [12, 8.5, 6.6];
const SHOE = 14, SOLE = 10.6;
// Straight ends and a quadratic bend around the joint, in weights of the two endpoints.
const BEND = 0.57;
const CURVE = [...[0, 0.25, 0.5, 0.75, 1].map((t) => [BEND * (1 - t) ** 2, BEND * t ** 2]), [0, 1]];
export const JOINTS = ['head', 'chest', 'back', 'waist', 'hips', ...SIDES.flatMap((s) => [...s.joints, ...s.leg])];
const TRUNK = [['head', 0], ['chest', 8], ['back', 17], ['waist', 26], ['hips', 34]]; // where on the drop
export const LIMBS = 2 * (2 * CURVE.length + 1 + HAND); // arm, leg, sole and hand per side
export const WHOLE = { armL: 1, armR: 1, legs: 1 };
export const PARTED = 2 * (2 * 2 + 1 + 1); // the halves of arm and leg, the sole and the hand
export const SHADOW = 9; // as far as a stroke is felt beyond its edge
const SOLID = ['head', 'hips', 'tipL', 'tipR', 'toeL', 'toeR'];

export class Body {
  constructor() {
    this.pose = REST.slice(); // as she holds it now
    this.view = 0;
    this.seen = this.pose;
    this.rotated = new Float32Array(SIZE);
    this.speed = new Float32Array(SIZE);
    this.goal = REST.slice();
    this.ghost = new Float32Array(GHOST.length * 3);
    this.shape = new Float32Array(12); // as the shader reads it: how far aside, how wide (each at the bottom, the hips, the chest, the top), tilt of hips and of shoulders
    this.angle = 0;
    this.wide = this.high = this.near = 1;
    this.x = this.y = 0;
    this.edge = new Float32Array(4);
    this.spot = new Float64Array(2);
    this.grown = new Float32Array(3); // left arm, right arm, legs
    this.bold = 0; // extra reach to hold out the microphone
    this.at = Object.fromEntries(JOINTS.map((n) => [n, { x: 0, y: 0, z: 0, r: 0, a: 0, s: 1 }]));
    this.count = 0; // strokes to be painted
    this.strokes = new Float32Array(LIMBS * 8); // as the shader reads them: from x y z r, to x y z r
    this.paint = new Float32Array(LIMBS * 4);
    this.dress = {};
    this.fingers = [new Float32Array(7), new Float32Array(7)];
    this.held = 0; // which side of the microphone her right hand is on, -1 to 1
    this.parts = 0; // strokes that lie together, so that the shader looks only at those that are near
    this.part = new Float32Array(PARTED * 8); // a line from x y to x y, how far around it they are seen or cast a shadow, how thick it is for the light around her, the first of them and the one after the last
    this.legs = new Float32Array(24); // hip, knee, heel and toe of each leg, before projection
    this.box = new Float32Array(4); // what she covers, in pixels of the stage
    this.solve(); // at rest she is round, whatever the reckoning says of that pose
    this.round = Float32Array.of(...this.raw);
    this.solve();
  }
  raw = new Float32Array(9); // aside and wide, four each, and high
  round = Float32Array.of(0, 0, 0, 0, 1, 1, 1, 1, 1);
  weights = new Float32Array(PARTS.length);
  // The detail over the pose. `tuned`: there is some, or what is left of one still dies away; without it none of this is reckoned.
  tuned = false;
  asked = false;
  fine = new Float32Array(FINE); // chest, back, waist, hips; then shoulder, elbow, wrist, hip, knee, ankle, toe of the left side and of the right
  fineV = new Float32Array(FINE);
  fineTo = new Float32Array(FINE);
  bend = new Float32Array(DIGITS); // how far each joint of the fingers is bent, and how much that counts against the shape of the hand
  bendTo = new Float32Array(DIGITS);
  known = new Float32Array(DIGITS);
  knownTo = new Float32Array(DIGITS);
  limb = null; // the directions her limbs are drawn from, a pose
  turned = new Float32Array(SIZE);
  slip = 0; // how far the detail has moved her hips aside, over feet that stay

  /** The pose she is to have: `under`, over which `act` lies with its own weights. `detail` belongs to `under`, `act.detail` to `act`:
   *  { spine: 4 numbers, chest, back, waist, hips, -1 to 1 to her side (the right of the screen while she faces us);
   *    limbs: 7 a side, L then R: shoulder, elbow, wrist, hip, knee, ankle, toe, radians in her own plane, clockwise while she faces us;
   *    bends: 15 a hand, L then R, thumb to little finger, root to tip, 0 straight to 1 bent, -1 where nobody knows }.
   *  Each of the three may be missing. An act without a pose has all the weight for its detail where it names none. */
  aim(under, act, detail = null) {
    const { goal, weights } = this;
    const own = act?.detail ?? null, over = act?.pose;
    goal.set(under);
    for (let i = 0; i < PARTS.length; i++) weights[i] = over || own ? act[PARTS[i]] ?? (over ? 0 : 1) : 0;
    if (over) {
      for (let i = 0; i < SIZE; i++) {
        const k = weights[PART[i]];
        if (k) goal[i] += (over[i] - goal[i]) * k;
      }
    }
    this.asked = !!(own || detail);
    if (this.asked || this.tuned) this.tune(act, own, detail);
  }

  /** Where the detail is to go. A hand that is given a shape, or that holds the microphone, forgets the fingers of the dance. */
  tune(act, own, detail) {
    this.tuned = true;
    const { weights, fineTo, bendTo, knownTo } = this;
    for (let i = 0; i < 4; i++) fineTo[i] = clamp(laid(own?.spine, detail?.spine, i, weights[0]), -1, 1);
    for (let i = 0; i < 2; i++) {
      const holds = act?.[SIDES[i].stick] != null, arm = weights[2 + i];
      for (let j = 0; j < 7; j++) {
        const k = i * 7 + j;
        fineTo[4 + k] = holds && j === 2 ? 0 : clamp(laid(own?.limbs, detail?.limbs, k, j < 3 ? arm : weights[4]), -BENT[j], BENT[j]);
      }
      const hand = holds || act?.[SIDES[i].shape] ? 1 : arm;
      const a = holds ? null : own?.bends, b = detail?.bends;
      for (let k = i * 15; k < i * 15 + 15; k++) {
        const ka = a && a[k] >= 0 ? hand : 0, kb = b && b[k] >= 0 ? 1 - hand : 0;
        knownTo[k] = ka + kb;
        if (ka + kb > 0) bendTo[k] = clamp(((ka ? a[k] * ka : 0) + (kb ? b[k] * kb : 0)) / (ka + kb), 0, 1);
      }
    }
  }

  /** Liquid has weight: she follows some 30 ms behind, and what is loose goes on a little further. */
  move(h) {
    const { pose: p, speed: v, goal } = this;
    for (let i = 0; i < SIZE; i++) {
      const loose = i >= AT.foreL && i < AT.upperR || i >= AT.foreR && i < AT.thighL;
      const w = loose ? 46 : 62;
      const z = loose ? 0.62 : 0.8;
      v[i] += (w * w * (goal[i] - p[i]) - 2 * z * w * v[i]) * h;
      p[i] += v[i] * h;
    }
    if (!this.tuned) return;
    const { fine: d, fineV: s, fineTo } = this;
    let most = 0;
    for (let i = 0; i < FINE; i++) {
      const j = (i + 3) % 7, loose = i > 3 && (j === 1 || j === 2); // elbow and wrist, as above
      const w = loose ? 46 : 62;
      const z = loose ? 0.62 : 0.8;
      s[i] += (w * w * (fineTo[i] - d[i]) - 2 * z * w * s[i]) * h;
      d[i] += s[i] * h;
      most = Math.max(most, Math.abs(d[i]), Math.abs(s[i]));
    }
    if (this.asked || most > 1e-3) return;
    d.fill(0);
    s.fill(0);
    this.tuned = false;
  }

  /** Limbs come and go within a quarter of a second. */
  grow(want, dt, also) {
    const { grown } = this;
    for (let i = 0; i < grown.length; i++) {
      const name = i === 0 ? 'armL' : i === 1 ? 'armR' : 'legs';
      const to = Math.max(want[name] ?? 0, also?.[name] ?? 0);
      const step = dt / 0.25;
      grown[i] = clamp(to, grown[i] - step, grown[i] + step);
    }
    this.bold = clamp(also?.bold ?? 0, this.bold - dt / 0.25, this.bold + dt / 0.25);
  }

  /** Where the dancer inside has her joints, around her hips. */
  dancer() {
    const { pose, rotated, ghost: u, view } = this;
    const c = this.front = Math.cos(view), s = this.side = Math.sin(view);
    const p = this.seen = view ? rotated : pose;
    if (view) {
      // Only the projection turns. Springs and recorded steps stay in the dancer's frame, even after a seek.
      p[AT.roll] = pose[AT.roll] * c;
      for (let i = 0; i < SIZE; i += i ? 3 : 4) {
        p[i] = pose[i] * c + pose[i + 2] * s;
        p[i + 1] = pose[i + 1];
        p[i + 2] = pose[i + 2] * c - pose[i] * s;
      }
    }
    for (let i = 0; i < BONE.length; i++) {
      const [a, b, d, l] = BONE[i];
      const n = l / (Math.hypot(p[d], p[d + 1], p[d + 2]) || 1);
      u[b] = u[a] + p[d] * n;
      u[b + 1] = u[a + 1] + p[d + 1] * n;
      u[b + 2] = u[a + 2] + p[d + 2] * n;
    }
    this.limb = this.tuned ? this.articulate() : p;
  }

  /** The pose for her limbs alone, with every joint of the detail turned in her own plane, and then seen as the pose is. The drop keeps to the pose:
   *  a wrist must not make her wider. */
  articulate() {
    const { pose, turned, fine, front: c, side: s } = this;
    for (let i = 0; i < 2; i++) {
      const { bones } = SIDES[i];
      let angle = 0;
      for (let j = 0; j < 6; j++) {
        angle = (j === 3 ? 0 : angle) + fine[4 + i * 7 + j];
        const d = bones[j], cs = Math.cos(angle), sn = Math.sin(angle);
        const x = pose[d] * cs - pose[d + 1] * sn, z = pose[d + 2];
        turned[d] = x * c + z * s;
        turned[d + 1] = pose[d] * sn + pose[d + 1] * cs;
        turned[d + 2] = z * c - x * s;
      }
    }
    return turned;
  }

  /** The spine of the detail bends the line of her body, nothing else: each place pushes out its own height of the outline, and a crest that goes
   *  from the chest to the hips is seen to run down her. In the four numbers of that line, so that whatever reads them bends as well. */
  sway() {
    const { fine: d, shape: s } = this, k = (SWAY * this.front) / this.wide;
    const a = (1.1 * d[3] + 0.25 * d[2]) * k, b = (0.3 * d[3] + 2 * d[2] + (4 / 3) * d[1]) * k;
    const c = ((4 / 3) * d[1] + 2 * d[0]) * k, e = 0.25 * d[0] * k;
    s[0] += a;
    s[1] += b;
    s[2] += c;
    s[3] += e;
    const t = HIP_AT, g = 1 - t;
    this.slip = (g * g * g * a + 3 * g * g * t * b + 3 * g * t * t * c + t * t * t * e) * this.wide;
  }

  /** The shape of the drop from the dancer inside. */
  solve(perspective = 1) {
    this.dancer();
    const { seen: p, ghost: u, shape: s, edge } = this;
    const hx = u[G.hips], hy = u[G.hips + 1], dx = u[G.head] - hx, dy = u[G.head + 1] - hy;
    // Which way is up for her: the spine as we see it. Bent straight at us it says nothing, and she keeps what she had.
    const long = Math.hypot(dx, dy);
    let turn = Math.atan2(dx, -dy);
    turn += Math.round((this.angle - turn) / (2 * Math.PI)) * 2 * Math.PI;
    const r = turn - Math.round(turn / (2 * Math.PI)) * 2 * Math.PI;
    turn += 0.7 * r * Math.exp(-r * r * 1.5) + p[AT.roll] * 0.4; // small leans are told a little louder
    const most = 0.2 * clamp(this.high, 0.5, 1); // a spine that swings through the line of sight would turn her over in one picture; flat on the floor her edge swings far
    this.angle += clamp((turn - this.angle) * smooth(6, 30, long), -most, most);
    const cs = Math.cos(this.angle), sn = Math.sin(this.angle);
    const aside = (j) => u[j] * cs + u[j + 1] * sn, down = (j) => u[j + 1] * cs - u[j] * sn;
    const feet = (aside(G.footL) + aside(G.footR)) / 2, ground = (down(G.footL) + down(G.footR)) / 2;
    const h = down(G.hips);

    // how the arms open, each side by itself: outwards, and upwards
    const open = (hand, shoulder, o) => clamp((o * (aside(hand) - aside(shoulder))) / ARM, 0, 1);
    const lift = (hand, shoulder) => clamp((down(shoulder) - down(hand)) / ARM, 0, 1);
    const flat = p[AT.shoulders] * cs + p[AT.shoulders + 1] * sn; // of her shoulders seen from the front, 0 from the side
    const o = -clamp(flat / 0.3, -1, 1);
    const outL = open(G.handL, G.shoulderL, o), outR = open(G.handR, G.shoulderR, -o);
    const upL = lift(G.handL, G.shoulderL), upR = lift(G.handR, G.shoulderR);

    // the line of her body, from the ground to the crown
    const k = 0.95;
    const c0 = feet * k * 0.8 + (aside(G.kneeL) + aside(G.kneeR)) * 0.1, c1 = aside(G.hips) * k * 1.25 + (aside(G.waist) - aside(G.hips)) * 0.4, c2 = aside(G.chest) * k * 1.25 - o * (outR - outL) * 9;
    const c3 = aside(G.head) * k - o * (upR - upL) * 11;
    const mean = (c0 + c1 + c2 + c3) / 4;
    const spine = long / TALL.spine, legs = clamp((ground - h) / TALL.legs, 0.15, 1.2);
    const arms = (upL + upR) / 2;
    const spread = Math.abs(aside(G.footL) - aside(G.footR)) / LEG;
    const { raw, round } = this;
    raw[0] = c0 - mean;
    raw[1] = c1 - mean;
    raw[2] = c2 - mean;
    raw[3] = c3 - mean;
    raw[4] = clamp(0.84 + 0.42 * spread, 0.8, 1.35);
    raw[5] = 0.98 + 0.12 * (1 - spine);
    raw[6] = (0.86 + 0.13 * Math.abs(flat)) * (1 + 0.24 * (outL + outR));
    raw[7] = clamp(0.95 + (u[G.head + 2] - u[G.hips + 2]) / 190 - 0.2 * arms, 0.68, 1.35);
    raw[8] = clamp(0.4 * spine + 0.85 * legs - 0.25 + 0.32 * arms, 0.56, 1.42);
    // What her arms and legs show themselves while they are there, the drop need not say as well.
    const { grown } = this;
    const legged = smooth(0, 1, grown[2]), armed = smooth(0, 1, (grown[0] + grown[1]) / 2);
    raw[4] = lerp(raw[4], round[4], legged * 0.7);
    raw[6] = lerp(raw[6], round[6], armed * 0.6);
    raw[7] = lerp(raw[7], round[7], armed * 0.5);
    raw[8] = lerp(raw[8], round[8], Math.max(legged * 0.72, armed * 0.45));
    const f0 = soft((raw[0] - round[0]) * LOUD, 38), f1 = soft((raw[1] - round[1]) * LOUD, 32), f2 = soft((raw[2] - round[2]) * LOUD, 32), f3 = soft((raw[3] - round[3]) * LOUD, 38);
    const w0 = raw[4] / round[4], w1 = raw[5] / round[5], w2 = raw[6] / round[6], w3 = raw[7] / round[7];
    this.high = raw[8] / round[8];
    this.wide = this.high ** -0.6;
    const tilt = (d) => { // of a line, as we see it
      const x = p[d] * cs + p[d + 1] * sn, y = p[d + 1] * cs - p[d] * sn;
      return soft((y * x) / (Math.abs(x) + 0.12), 0.42);
    };
    // through these four she goes; the curve wants its inner handles
    s[0] = f0 / this.wide;
    s[1] = (-5 * f0 + 18 * f1 - 9 * f2 + 2 * f3) / 6 / this.wide;
    s[2] = (2 * f0 - 9 * f1 + 18 * f2 - 5 * f3) / 6 / this.wide;
    s[3] = f3 / this.wide;
    s[4] = w0;
    s[5] = (-5 * w0 + 18 * w1 - 9 * w2 + 2 * w3) / 6;
    s[6] = (2 * w0 - 9 * w1 + 18 * w2 - 5 * w3) / 6;
    s[7] = w3;
    s[8] = tilt(AT.hips) * 0.8;
    s[9] = tilt(AT.shoulders);
    this.slip = 0;
    if (this.tuned) this.sway();
    this.near = 1 + perspective * clamp(p[AT.z], -60, 60) / 230;

    // She stands on whatever of her is lowest; with legs these.
    this.x = this.y = 0;
    let left = 1e9, top = 1e9, right = -1e9, low = -1e9;
    const { wide, high } = this;
    for (let i = 0, m = 0; i < EDGE; i++, m += 6) { // as skin() does it
      const qx = COS[i], a = MIX[m], b = MIX[m + 1], c = MIX[m + 2], d = MIX[m + 3];
      const ex = (s[0] * a + s[1] * b + s[2] * c + s[3] * d + (s[4] * a + s[5] * b + s[6] * c + s[7] * d) * qx) * wide;
      const ey = (SIN[i] + (s[8] * MIX[m + 4] + s[9] * MIX[m + 5]) * qx) * high;
      const px = cs * ex - sn * ey, py = sn * ex + cs * ey;
      if (px < left) left = px;
      if (px > right) right = px;
      if (py < top) top = py;
      if (py > low) low = py;
    }
    edge[0] = left;
    edge[1] = top;
    edge[2] = right;
    edge[3] = low;
    this.x = soft(p[AT.x], 52) * 0.85 + (hx * cs + mean * cs * 0.75);
    this.y = SKIN - edge[3] - p[AT.lift] * 0.85;
    if (grown[2] > 0) this.step(legged);
  }

  /** The legs follow the same pose as the drop. Lift all of her by the lower sole, never by the mean of the two. */
  step(g) {
    const { legs: q, limb: p, spot, front, side, fine } = this;
    const slip = 0.5 * this.slip * g, slipX = slip * Math.cos(this.angle), slipY = slip * Math.sin(this.angle);
    const floor = SKIN - this.seen[AT.lift] * 0.85;
    let low = floor;
    for (let i = 0; i < 2; i++) {
      const { sign, thigh, shin, toe } = SIDES[i];
      this.skin(sign * 21 * front, 44);
      const j = i * 12;
      q[j] = spot[0]; q[j + 1] = spot[1]; q[j + 2] = front - sign * 21 * side;
      for (let k = 0; k < 3; k++) {
        const back = k === 0 ? slipX : k === 1 ? slipY : 0; // the hips go aside, the feet do not
        q[j + 3 + k] = q[j + k] + g * 35 * p[thigh + k] - back;
        q[j + 6 + k] = q[j + 3 + k] + g * 33 * p[shin + k] - back;
      }
      let dx = sign * 0.38 * front + p[toe], dy = p[toe + 1] * 0.78 - 0.27, dz = p[toe + 2] - sign * 0.38 * side;
      const length = SHOE * g / Math.max(0.25, Math.hypot(dx, dy));
      const curl = fine[10 + i * 7];
      if (curl) { // the front half of the foot by itself
        const x = dx * front - dz * side, cs = Math.cos(curl) - 1, sn = Math.sin(curl);
        const more = 0.6 * (x * cs - dy * sn);
        dy += 0.6 * (x * sn + dy * cs);
        dx += more * front;
        dz -= more * side;
      }
      q[j + 9] = q[j + 6] + dx * length;
      q[j + 10] = q[j + 7] + dy * length;
      q[j + 11] = q[j + 8] + dz * g * 5;
      low = Math.max(low, q[j + 7] + (SOLE - 1) * g, q[j + 10] + SOLE * g);
    }
    const lift = low - floor;
    this.y -= lift;
    for (let i = 1; i < q.length; i += 3) q[i] -= lift;
  }

  /** Where a point of the round drop is now, in units, into `spot`. The shader goes the same way back. */
  skin(qx, qy) {
    const { shape: s, spot } = this;
    const t = along(qy / SKIN), g = 1 - t;
    const a = g * g * g, b = 3 * g * g * t, c = 3 * g * t * t, d = t * t * t;
    const x = (s[0] * a + s[1] * b + s[2] * c + s[3] * d + (s[4] * a + s[5] * b + s[6] * c + s[7] * d) * qx) * this.wide;
    const y = (qy + (s[8] * g + s[9] * t) * qx) * this.high;
    const cs = Math.cos(this.angle), sn = Math.sin(this.angle);
    spot[0] = this.x + cs * x - sn * y;
    spot[1] = this.y + sn * x + cs * y;
  }

  /** The matrix of the drop before it bends (`round`), and of what lies on her face (`face`), from that of her frame. */
  matrices(m, round, face) {
    const { shape: s, wide, high, near } = this;
    const cs = Math.cos(this.angle) * near, sn = Math.sin(this.angle) * near;
    const a = m[0] * cs + m[2] * sn, b = m[1] * cs + m[3] * sn, c = m[2] * cs - m[0] * sn, d = m[3] * cs - m[1] * sn;
    round[0] = a * wide;
    round[1] = b * wide;
    round[2] = c * high;
    round[3] = d * high;
    const w = (s[4] + 3 * s[5] + 3 * s[6] + s[7]) / 8; // in her middle
    const bend = (0.75 * (s[0] + s[1] - s[2] - s[3])) / (2 * SKIN), tilt = (s[8] + s[9]) / 2;
    face[0] = round[0] * w + round[2] * tilt;
    face[1] = round[1] * w + round[3] * tilt;
    face[2] = round[2] + round[0] * bend;
    face[3] = round[3] + round[1] * bend;
  }

  /** The solid silhouette in stage pixels, after the liquid ripple, tilt and squash. */
  project(m, x, y, act, dt, colors, hands, tips, rim, learnedAt) {
    const { at, box, legs, grown, near, spot, limb: p } = this;
    const size = Math.sqrt(Math.abs(m[0] * m[3] - m[1] * m[2])) * near;
    this.count = 0;
    this.parts = 0;
    box[0] = box[1] = 1e9;
    box[2] = box[3] = -1e9;
    const put = (o, ux, uy, z, r) => {
      o.x = x + (m[0] * ux + m[2] * uy) * near;
      o.y = y + (m[1] * ux + m[3] * uy) * near;
      o.z = z;
      o.s = size;
      o.r = r * size;
    };
    for (let i = 0; i < TRUNK.length; i++) {
      this.skin(0, TRUNK[i][1]);
      const o = at[TRUNK[i][0]];
      put(o, spot[0], spot[1], 0, i ? 46 : SKIN);
      o.a = this.angle;
    }
    for (let i = 0; i < EDGE; i++) {
      const wave = rim ? rim[i * (rim.length / EDGE)] : 0;
      const scale = 1 + wave * (1 + 0.5 * wave);
      this.skin(COS[i] * scale, SIN[i] * scale);
      this.cover(x + (m[0] * spot[0] + m[2] * spot[1]) * near, y + (m[1] * spot[0] + m[3] * spot[1]) * near, 0);
    }
    const clear = learnedAt != null && size > 0.001 ? (this.clearance ??= new Clearance(CURVE)) : null;
    if (clear) clear.project(this, m, x, y, size, learnedAt);
    else if (this.clearance?.time != null) this.clearance.reset();
    const ease = 1 - Math.exp(-dt * 26);
    const g = smooth(0, 1, grown[2]);
    for (let i = 0; i < 2; i++) {
      const { sign, arm, joints, leg } = SIDES[i];
      if (g) {
        const j = i * 12, hip = at[leg[0]], knee = at[leg[1]], foot = at[leg[2]], toe = at[leg[3]];
        put(hip, legs[j], legs[j + 1], legs[j + 2], 13.8 * g);
        put(knee, legs[j + 3], legs[j + 4], legs[j + 5], 9.5 * g);
        put(foot, legs[j + 6], legs[j + 7], legs[j + 8], 7.4 * g);
        put(toe, legs[j + 9], legs[j + 10], legs[j + 11], SOLE * g);
        this.curve(hip, knee, foot, colors[1], colors[2]);
        foot.a = toe.a = Math.atan2(toe.y - foot.y, toe.x - foot.x);
        foot.r = (SOLE - 1) * g * size;
        this.stroke(foot.x, foot.y, foot.z * size, foot.r, toe.x, toe.y, toe.z * size, toe.r, this.dress.foot, colors[2][0], colors[2][1], colors[2][2]);
        this.together(this.count - 1, foot.x, foot.y, toe.x, toe.y, 1);
      } else for (const joint of leg) at[joint].r = 0;

      const reach = smooth(0, 1, grown[i]);
      if (!reach) {
        if (clear) clear.arms[i] = null;
        for (const joint of joints) at[joint].r = 0;
        continue;
      }
      this.skin(sign * 49 * this.front, 2);
      let ux = spot[0], uy = spot[1], uz = 5 * this.front - sign * 49 * this.side;
      const fat = Math.min(1, reach * 1.8);
      const shoulder = at[joints[0]], elbow = at[joints[1]], wrist = at[joints[2]], palm = at[joints[3]];
      put(shoulder, ux, uy, uz, RADIUS[0] * fat);
      for (let j = 0; j < 2; j++) {
        const d = arm[j], len = reach * lerp(LENGTH[j], j ? 44 : 46, this.bold);
        ux += p[d] * len;
        uy += p[d + 1] * len;
        uz += p[d + 2] * len;
        const from = at[joints[j]], to = at[joints[j + 1]];
        put(to, ux, uy, uz + 34 * smooth(2, 16, uz), RADIUS[j + 1] * fat);
        to.a = Math.atan2(to.y - from.y, to.x - from.x);
      }
      shoulder.a = elbow.a;
      const first = this.count, part = this.parts;
      this.curve(shoulder, elbow, wrist, colors[1], colors[0]);
      const d = arm[2], length = reach * 9.5 / Math.max(0.35, Math.hypot(p[d], p[d + 1]));
      const { shape, stick: around, scale: swell } = SIDES[i], held = act?.[shape], stick = act?.[around];
      const scale = fat * lerp(1, (act?.[swell] ?? 1) * 0.8, this.bold);
      // Before her body a hand that bends away from us stays in front of its own forearm. One behind her is hidden, and one around the microphone lies as deep as that.
      const lead = stick == null && p[d + 2] < 0 ? smooth(2, 16, uz) : 0;
      put(palm, ux + p[d] * length, uy + p[d + 1] * length, wrist.z + p[d + 2] * (1 - lead) * reach * 9.5, 10.7 * scale);
      palm.a = Math.atan2(palm.y - wrist.y, palm.x - wrist.x);
      let side = sign;
      if (stick != null) { // her fingers close around it, and her thumb is towards its head
        this.held += ((Math.sin(palm.a - stick) < 0 ? -1 : 1) - this.held) * ease;
        side = this.held;
        palm.a = stick + side * Math.PI / 2;
      }
      const hand = this.count;
      this.hand(i, side, wrist, palm, colors[0], scale * size, ease, held || hands?.[i], held ? null : tips);
      if (clear && stick == null) clear.arm(this, i, shoulder, elbow, wrist, palm, first, hand, part, dt);
      else if (clear) clear.arms[i] = null;
    }
  }

  curve(start, joint, end, base, tint) {
    let x = start.x, y = start.y, z = start.z, r = start.r, fromX = x, fromY = y;
    for (let j = 0; j < CURVE.length; j++) {
      const [a, b] = CURVE[j], mid = 1 - a - b, t = (j + 0.5) / CURVE.length;
      const nx = start.x * a + joint.x * mid + end.x * b, ny = start.y * a + joint.y * mid + end.y * b;
      const nz = start.z * a + joint.z * mid + end.z * b, nr = start.r * a + joint.r * mid + end.r * b;
      this.stroke(x, y, z * start.s, r, nx, ny, nz * start.s, nr, null,
        lerp(base[0], tint[0], t), lerp(base[1], tint[1], t), lerp(base[2], tint[2], t));
      x = nx; y = ny; z = nz; r = nr;
      if (j % 3 === 2) this.together(this.count - 3, fromX, fromY, fromX = x, fromY = y, 1);
    }
  }

  /** How far a joint of a finger is bent: what the detail knows of it, else `named`. */
  joint(k, named) {
    return named + (this.bend[k] - named) * this.known[k];
  }

  /** Every joint turns by itself: what bends comes towards us and folds over the palm. */
  hand(i, sign, wrist, palm, color, size, ease, shape, tips) {
    const f = this.fingers[i], named = HANDS[shape] ?? HANDS.soft;
    for (let k = 0; k < f.length; k++) f[k] += ((tips ? seen(tips, i * 6, k) : named[k]) - f[k]) * ease;
    const { bend, bendTo, known, knownTo } = this, own = i * 15;
    for (let k = own; k < own + 15; k++) {
      if (knownTo[k]) bend[k] = known[k] ? lerp(bend[k], bendTo[k], ease) : bendTo[k];
      known[k] += (knownTo[k] - known[k]) * ease;
      if (!knownTo[k] && known[k] < 1e-3) known[k] = 0;
    }
    const z = palm.z * palm.s, cloth = this.dress.hand, first = this.count;
    const dx = Math.cos(palm.a) * size, dy = Math.sin(palm.a) * size;
    let px, py, pz, pr;
    const to = (along, aside, up, r, bone) => {
      const across = sign * (aside - up * SLANT), raised = up * 0.9 + aside * 0.3;
      const a = across * this.front + raised * this.side;
      const x = palm.x + dx * along + dy * a, y = palm.y + dy * along - dx * a, depth = z + (raised * this.front - across * this.side) * size;
      r *= size;
      if (bone) this.stroke(px, py, pz, pr, x, y, depth, r, cloth, color[0], color[1], color[2], true);
      px = x; py = y; pz = depth; pr = r;
    };
    this.stroke(wrist.x, wrist.y, wrist.z * wrist.s, wrist.r, palm.x, palm.y, z - (4.2 + 2.8 * this.joint(own + 6, 1 - f[1])) * size, palm.r, cloth, color[0], color[1], color[2]);
    let tipAlong, tipAside, tipUp; // of the index
    for (let j = FINGERS.length - 1; j >= 0; j--) {
      const [knuckle, lane, fan, length, r] = FINGERS[j], root = own + 3 * (j + 1), a = fan * (1 - this.joint(root, 1 - f[j])) * (0.35 + 1.1 * f[5]);
      let along = knuckle, aside = lane, up = 1.5, turn = 0;
      to(along, aside, up, r * 1.12, false);
      for (let n = 0; n < 3; n++) {
        const [part, most, late, thick] = PHALANX[n];
        turn += most * this.joint(root + n, (1 - f[j]) ** late);
        const flat = Math.cos(turn) * length * part;
        along += flat * Math.cos(a);
        aside += flat * Math.sin(a);
        up += Math.sin(turn) * length * part;
        to(along, aside, up, r * thick, true);
      }
      [tipAlong, tipAside, tipUp] = [along, aside, up];
    }
    const index = this.joint(own + 3, 1 - f[0]), touch = 0.85 * f[6] * smooth(0.15, 0.45, 1 - index);
    // The root of the thumb lays it across the palm, against the other fingers; its two other joints bend from wherever that has brought it.
    const across = this.joint(own, 1 - f[4]), middle = this.joint(own + 1, 1 - f[4]), last = bend[own + 2] * known[own + 2];
    let turn = lerp(1.12, 0.25, across), lift = lerp(0.12, 1.25, across);
    const along = -4 + THUMB[0] * Math.cos(lift) * Math.cos(turn), aside = 6.4 + THUMB[0] * Math.cos(lift) * Math.sin(turn), up = 1 + THUMB[0] * Math.sin(lift) + 2.5 * across * index;
    turn += lerp(-0.07, -1.05, middle);
    lift += lerp(-0.12, -0.45, middle);
    let endAlong = along + THUMB[1] * Math.cos(lift) * Math.cos(turn), endAside = aside + THUMB[1] * Math.cos(lift) * Math.sin(turn), endUp = up + THUMB[1] * Math.sin(lift);
    turn -= last;
    lift -= 0.35 * last;
    endAlong = lerp(endAlong + THUMB[2] * Math.cos(lift) * Math.cos(turn), tipAlong + 2.4, touch);
    endAside = lerp(endAside + THUMB[2] * Math.cos(lift) * Math.sin(turn), tipAside - 0.8, touch);
    endUp = lerp(endUp + THUMB[2] * Math.sin(lift), tipUp + 4, touch);
    to(-4, 6.4, 1, 4.5, false);
    to(lerp(along, (endAlong - 4) / 2 - 1, touch), lerp(aside, (endAside + 6.4) / 2 + 4.4, touch), lerp(up, (endUp + 1) / 2, touch), 3.9, true);
    to(endAlong, endAside, endUp, 3.2, true);
    this.together(first, palm.x, palm.y, palm.x, palm.y, 0.6);
  }

  /** `bone`: it is slimmer between its ends, as a phalanx is between two joints. */
  stroke(x0, y0, z0, r0, x1, y1, z1, r1, cloth, red, green, blue, bone) {
    const { strokes: s, paint: c } = this;
    let k = this.count * 8;
    s[k] = x0; s[k + 1] = y0; s[k + 2] = z0; s[k + 3] = r0;
    s[k + 4] = x1; s[k + 5] = y1; s[k + 6] = z1; s[k + 7] = r1;
    k = this.count++ * 4;
    const a = cloth ? cloth[3] ?? 1 : 0;
    c[k] = a ? lerp(red, cloth[0], a) : red;
    c[k + 1] = a ? lerp(green, cloth[1], a) : green;
    c[k + 2] = a ? lerp(blue, cloth[2], a) : blue;
    c[k + 3] = bone ? a + 2 : a;
    this.cover(x0, y0, r0);
    this.cover(x1, y1, r1);
  }

  /** The strokes from `first` on lie together around a line. */
  together(first, x0, y0, x1, y1, light) {
    const { strokes: s } = this, dx = x1 - x0, dy = y1 - y0, l = dx * dx + dy * dy || 1;
    let most = 0;
    for (let k = first * 8; k < this.count * 8; k += 4) {
      const t = clamp(((s[k] - x0) * dx + (s[k + 1] - y0) * dy) / l, 0, 1);
      most = Math.max(most, Math.hypot(s[k] - x0 - dx * t, s[k + 1] - y0 - dy * t) + s[k + 3]);
    }
    this.part.set([x0, y0, x1, y1, most + SHADOW * this.at.head.s, most * light, first, this.count], this.parts++ * 8);
  }

  cover(x, y, r) {
    const { box } = this;
    box[0] = Math.min(box[0], x - r);
    box[1] = Math.min(box[1], y - r);
    box[2] = Math.max(box[2], x + r);
    box[3] = Math.max(box[3], y + r);
  }

  /** Circles that stand for her when something meets her: x, y, r in pixels. Returns how many. Limbs that are not there have no size. */
  colliders(out) {
    const { at } = this;
    for (let i = 0; i < SOLID.length; i++) {
      const o = at[SOLID[i]];
      out[i * 3] = o.x;
      out[i * 3 + 1] = o.y;
      out[i * 3 + 2] = o.r;
    }
    return SOLID.length;
  }
}
