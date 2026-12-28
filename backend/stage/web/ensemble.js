// A song danced by a group: several drops, each with a dance, a place, shoes and a small thing of its own, and the camera of that stage. The server sends it
// with the song as `music.ensemble`, only when it has been reviewed; here it is read once and strictly, and whatever is not whole is none: then she dances alone.
//
// Everything is a function of the song's time in frames of a thirtieth of a second. Lengths are standing heights of a dancer: x to the right as seen from the
// front, y up, z towards the front. The camera is `range` away from the point it looks at, `yaw` degrees round it from the front towards +x, `elevation` degrees
// up; a positive roll leans the head of the camera to its right. `shot` counts the shots: from one to the next is a cut, and nothing is mixed across it.
//
// A narrow screen shows less to both sides than the picture for which a camera was planned: there the lens of a whole shot stands further back, see Score.back().
//
// Score, Entrance and the functions know no page and no graphics card; the worker that builds the scenes (bake.js) has a Score as well, without the dances, and keeps
// their places and the looks at them free. Troupe has the drops: each is a whole Velody of the painter that paints her in a song, painted into a field of one
// picture that they share.
import { AT, JOINTS as LANDMARKS, LIMBS, SIZE, WHOLE } from './body.js';
import { R, TALL, WIDE } from './blocking.js';
import { TIPS } from './dance.js';
import { boxes, meets } from './forms.js';
import { STEP } from './moves.js';
import { MIDDLE } from './pace.js';

export const FPS = 30;
export const HIGH = 3 * R; // m that a drop stands high: its middle is two radii over the ground
const LEAST = 2, MOST = 13; // of them; the painter has room for sixteen
const JOINTS = 30; // of the fingers of both hands
const VOICE = new Set(['vocal', 'rap', 'chorus', 'harmony', 'adlib']);
const ROLES = new Set([...VOICE, 'centre', 'camera', 'dance']); // as in editions.py
const EDGE = 2; // frames of tolerance when matching roles to measured appearances
const EMPTY = 2 * FPS; // frames: a stage that is empty for so short a time stays theirs
const SWAP = 2; // s: a scene gives way at a cut that is so near
const LIFT = (0.85 * R * STEP[AT.lift]) / 60; // m over the ground for a step of the table, as Velody.airborne
const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
const lerp = (a, b, t) => a + (b - a) * t;
const smooth = (t) => (t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t));
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const unit = (v) => {
  const l = Math.hypot(...v) || 1;
  return v.map((x) => x / l);
};
const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];

// ---------------------------------------------------------------- reading

const must = (ok, what) => {
  if (!ok) throw new Error(what);
};
const whole = (v, a, b) => Number.isInteger(v) && v >= a && v <= b;
const color = (text, what) => {
  must(typeof text === 'string' && /^#[0-9a-f]{6}$/i.test(text), what);
  return [1, 3, 5].map((k) => parseInt(text.slice(k, k + 2), 16) / 255);
};
/** `n` rows of `w` numbers, one after the other. */
function flat(rows, n, w, what) {
  must(Array.isArray(rows) && rows.length === n, what);
  const out = new Float64Array(n * w);
  for (let i = 0; i < n; i++) {
    const row = rows[i];
    must(Array.isArray(row) && row.length === w, what);
    for (let k = 0; k < w; k++) {
      must(typeof row[k] === 'number' && Math.abs(row[k]) < 1e4, what); // NaN is not less
      out[i * w + k] = row[k];
    }
  }
  return out;
}
function bytes(text, Kind, size, what) {
  must(typeof text === 'string', what);
  const raw = atob(text);
  must(raw.length === size, what);
  const out = new Kind(size);
  for (let i = 0; i < size; i++) out[i] = raw.charCodeAt(i);
  return out;
}

function member({ id, shoe, accent, on, root, table, fingers, bends }, n) {
  must(typeof id === 'string' && id, 'a member without an id');
  const what = (part) => `${id}: ${part}`;
  must(Array.isArray(on), what('on'));
  const ranges = [];
  let end = 0;
  for (const range of on) {
    must(Array.isArray(range) && range.length === 2 && whole(range[0], end, n - 1) && whole(range[1], range[0] + 1, n), what('on'));
    if (ranges.length && range[0] === end) ranges.at(-1)[1] = range[1];
    else ranges.push([...range]);
    end = range[1];
  }
  const data = bytes(table, Int8Array, n * SIZE, what('table'));
  for (const [a, b] of ranges) for (let i = a * SIZE; i < b * SIZE; i += SIZE) for (let k = i + 4; k < i + SIZE; k += 3) {
    must(data[k] ** 2 + data[k + 1] ** 2 + data[k + 2] ** 2 > 4000, what('a bone without a direction')); // half as long as it should be
  }
  const tips = fingers == null ? null : bytes(fingers, Uint8Array, n * 2 * TIPS, what('fingers'));
  must(!tips || tips.every((v) => v <= 9), what('fingers'));
  return { id, shoe: color(shoe, what('shoe')), accent: color(accent, what('accent')), tint: accent, on: ranges, root: flat(root, n, 2, what('root')), table: data, tips,
    leap: Float32Array.from({ length: n }, (_, f) => Math.max(0, data[f * SIZE + AT.lift]) * LIFT), bends: bends == null ? null : bytes(bends, Uint8Array, n * JOINTS, what('bends')) };
}

/** Who does what, and when. Everybody has a dance, nobody dances or leads who is off, and there is one centre and one subject of the camera at a time.
 *  Only a voice needs nobody on the stage; where there is none the song is instrumental. */
function parts(rows, members, n) {
  must(Array.isArray(rows), 'roles');
  const out = rows.map((r) => {
    must(ROLES.has(r?.role) && whole(r.from, 0, n - 1) && whole(r.till, r.from + 1, n) && Array.isArray(r.members) && r.members.length, 'roles');
    const edge = r.till - r.from > 2 * EDGE ? EDGE : 0;
    let who = 0;
    for (const id of r.members) {
      const i = members.findIndex((m) => m.id === id);
      must(i >= 0 && !((who >> i) & 1), `${r.role} from ${r.from}: a stranger, or one twice`);
      must(VOICE.has(r.role) || members[i].on.some(([a, b]) => a <= r.from + edge && b >= r.till - edge), `${r.role} from ${r.from}: ${id} is off`);
      who |= 1 << i;
    }
    return { role: r.role, from: r.from, till: r.till, who };
  });
  members.forEach((m, i) => must(out.some((r) => r.role === 'dance' && (r.who >> i) & 1), `${m.id}: no dance`));
  const single = out.filter((r) => r.role === 'centre' || r.role === 'camera');
  single.forEach((a, i) => must(single.every((b, k) => k <= i || a.role !== b.role || a.who === b.who || a.till <= b.from || b.till <= a.from), `${a.role} from ${a.from}: two at once`));
  return out;
}

/** Whether two pieces of plain JSON say the same. */
function alike(a, b) {
  if (a === b) return true;
  if (!a || !b || typeof a !== 'object' || typeof b !== 'object' || Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a)) {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) if (!alike(a[i], b[i])) return false;
    return true;
  }
  const names = Object.keys(a);
  return names.length === Object.keys(b).length && names.every((k) => Object.hasOwn(b, k) && alike(a[k], b[k]));
}

/** The score of a group for the song `id`, or null when it is not whole or belongs to another recording: she dances alone then. */
export function readEnsemble(raw, id, say = (why) => console.warn('ensemble:', why)) {
  try {
    must(raw && typeof raw === 'object' && raw.version === 1, 'version');
    must(id != null && id !== '' && raw.recording === id, 'another recording');
    must(typeof raw.edition === 'string' && raw.edition, 'edition');
    must(raw.fps === FPS && whole(raw.frames, 2, 20 * 60 * FPS), 'clock');
    const n = raw.frames;
    must(Array.isArray(raw.members) && raw.members.length >= LEAST && raw.members.length <= MOST, 'members');
    const members = raw.members.map((m) => member(m ?? {}, n));
    const ids = members.map((m) => m.id);
    must(new Set(ids).size === ids.length, 'one member twice');
    const { rail, shot, aim } = raw.camera ?? {};
    must(Array.isArray(shot) && shot.length === n && shot.every((v) => Number.isInteger(v)), 'shot');
    const rails = flat(rail, n, 4, 'rail');
    for (let i = 0; i < n; i++) must(rails[i * 4 + 3] > 0, 'rail');
    return new Score({ raw, recording: raw.recording, edition: raw.edition, frames: n, members, rail: rails, aim: flat(aim, n, 3, 'aim'), roles: parts(raw.roles, members, n) }, shot);
  } catch (e) {
    say(e.message);
    return null;
  }
}

/** Rows `lo` to `hi` of a table at `f`, between two of them as a curve through their neighbours. */
function curve(table, w, lo, hi, f, out) {
  const x = clamp(f, lo, hi);
  const i = Math.min(Math.floor(x), Math.max(lo, hi - 1)), u = x - i;
  const a = Math.max(lo, i - 1) * w, b = i * w, c = Math.min(hi, i + 1) * w, d = Math.min(hi, i + 2) * w;
  for (let k = 0; k < w; k++) {
    const p = table[a + k], q = table[b + k], r = table[c + k], s = table[d + k];
    out[k] = q + 0.5 * u * (r - p + u * (2 * p - 5 * q + 4 * r - s + u * (3 * (q - r) + s - p)));
  }
  return out;
}

// ---------------------------------------------------------------- what is when

export class Score {
  constructor(parts, shot) {
    Object.assign(this, parts);
    const { rail, frames, members } = this;
    this.cuts = [0]; // the first frame of every shot
    for (let i = 1; i < frames; i++) if (shot[i] !== shot[i - 1]) this.cuts.push(i);
    for (const k of [0, 2]) for (let i = 1; i < frames; i++) rail[i * 4 + k] += 360 * Math.round((rail[(i - 1) * 4 + k] - rail[i * 4 + k]) / 360); // from 179 to -179 are two degrees
    this.spans = []; // when the stage is theirs
    for (const [a, b] of members.flatMap((m) => m.on).sort((p, q) => p[0] - q[0])) {
      const last = this.spans.at(-1);
      if (last && a - last[1] <= EMPTY) last[1] = Math.max(last[1], b);
      else this.spans.push([a, b]);
    }
    this.row = new Float64Array(4);
    this.spot = new Float64Array(3);
  }

  /** The same score again, to the last number: nothing has to be read anew. The name of an edition does not tell that. */
  same(raw, id) {
    if (!raw || id !== this.recording || !alike(raw, this.raw)) return false;
    this.raw = raw; // the song keeps this one: the other need not stay in memory
    return true;
  }

  active(t) {
    const f = t * FPS;
    return this.spans.some(([a, b]) => f >= a && f < b);
  }

  /** In which shot a frame is. */
  segment(f) {
    const { cuts } = this;
    let a = 0, b = cuts.length - 1;
    while (a < b) {
      const m = (a + b + 1) >> 1;
      if (cuts[m] <= f) a = m;
      else b = m - 1;
    }
    return a;
  }

  /** The cut that is nearest to a moment, or the moment itself when there is none near. */
  near(t) {
    const k = this.segment(t * FPS);
    const best = [this.cuts[k], this.cuts[k + 1] ?? Infinity].map((c) => c / FPS).filter((c) => c > 0).reduce((a, c) => (Math.abs(c - t) < Math.abs(a - t) ? c : a), Infinity);
    return Math.abs(best - t) <= SWAP ? best : t;
  }

  /** The next cut, or the moment itself when one would have to wait long for it. */
  next(t) {
    const c = (this.cuts[this.segment(t * FPS) + 1] ?? Infinity) / FPS;
    return c - t < 8 ? c : t;
  }

  /** Between which frames they may be in a scene: at both its ends it gives way at a cut that is near. */
  during(way, s) {
    const till = way.scenes[s.k + 1] ? Math.ceil(Math.max(s.end, this.near(s.end)) * FPS) : this.frames;
    return [Math.max(0, Math.floor(Math.min(s.t, this.near(s.t)) * FPS)), Math.min(this.frames, till)];
  }

  /** In which of its times on the stage a member is at a frame; -1 when it is off. */
  range(i, f) {
    return this.members[i].on.findIndex(([a, b]) => f >= a && f < b);
  }

  /** Keep every interpolated channel inside both this appearance and this shot. */
  sample(m, table, width, r, f, out) {
    const [a, b] = m.on[r], k = this.segment(f);
    return curve(table, width, Math.max(a, this.cuts[k]), Math.min(b, this.cuts[k + 1] ?? this.frames) - 1, f, out);
  }

  root(i, r, f, out) {
    const m = this.members[i];
    return this.sample(m, m.root, 2, r, f, out);
  }

  pose(i, r, f, out) {
    const m = this.members[i];
    this.sample(m, m.table, SIZE, r, f, out);
    for (let k = 0; k < SIZE; k++) out[k] *= STEP[k];
    if (out[AT.lift] < 0) out[AT.lift] = 0;
    return out;
  }

  /** What its fingers do, 0 to 1, as Dancer.fingers. */
  tips(i, r, f, out) {
    const m = this.members[i];
    this.sample(m, m.tips, 2 * TIPS, r, f, out);
    for (let k = 0; k < out.length; k++) out[k] = clamp(out[k] / 9, 0, 1);
    return out;
  }

  /** How far every joint of its fingers is bent, 0 to 1, -1 where nobody has seen it, as Body.aim() wants it. */
  bends(i, r, f, out) {
    const { bends } = this.members[i], [a, b] = this.members[i].on[r];
    const shot = this.segment(f), last = Math.min(b, this.cuts[shot + 1] ?? this.frames) - 1;
    const x = clamp(f, Math.max(a, this.cuts[shot]), last), k = Math.floor(x), u = x - k;
    const p = k * JOINTS, q = Math.min(last, k + 1) * JOINTS;
    for (let j = 0; j < JOINTS; j++) {
      const [v, w] = [bends[p + j], bends[q + j]];
      out[j] = v === 255 && w === 255 ? -1 : (v === 255 ? w : w === 255 ? v : lerp(v, w, u)) / 254;
    }
    return out;
  }

  /** Who sings, as bits; 0 when nobody is named. */
  voices(f) {
    let who = 0;
    for (const r of this.roles) if (f >= r.from && f < r.till && VOICE.has(r.role)) who |= r.who;
    return who;
  }

  /** The camera of a frame: {yaw, elevation, roll, range, aim, shot}. */
  camera(f, out = {}) {
    const k = this.segment(f), lo = this.cuts[k], hi = (this.cuts[k + 1] ?? this.frames) - 1;
    [out.yaw, out.elevation, out.roll, out.range] = curve(this.rail, 4, lo, hi, f, this.row);
    out.range = Math.max(0.05, out.range);
    out.aim = [...curve(this.aim, 3, lo, hi, f, this.spot)];
    out.shot = k;
    return out;
  }

  /** Where they are and what the camera does, as plain data for the worker: without the dances, which are nearly all of a score. `Score.of` makes a score of that again. */
  route() {
    const { frames, cuts, rail, aim, roles, members } = this;
    return { frames, cuts, rail, aim, roles, members: members.map(({ on, root, leap }) => ({ on, root, leap })) };
  }

  static of(route) {
    return Object.setPrototypeOf({ ...route, row: new Float64Array(4), spot: new Float64Array(3) }, Score.prototype);
  }

  /** How much further back than planned the lens of shot `k` stands on a screen {tx, ty}, in standing heights. One number for the whole shot, so that it moves, or stands
   *  still, as it was planned; 0 where the screen shows as much as the plan did, and for a shot that is meant to cut them off. */
  back(k, { tx, ty }) {
    const { screen } = this;
    if (!(Math.abs(screen?.tx - tx) < 1e-6 && Math.abs(screen.ty - ty) < 1e-6)) this.screen = { tx, ty, by: new Float64Array(this.cuts.length).fill(NaN) };
    const { by } = this.screen;
    if (Number.isNaN(by[k])) by[k] = this.retreat(k, tx, ty);
    return by[k];
  }

  retreat(k, tx, ty) {
    const lo = this.cuts[k], hi = (this.cuts[k + 1] ?? this.frames) - 1, step = Math.max(3, Math.ceil((hi - lo) / LOOKS));
    const named = this.roles.filter((r) => r.role === 'camera' && r.from <= hi && r.till > lo);
    let [most, full, all] = [0, 0, 0];
    for (let f = lo; ; f = Math.min(hi, f + step)) {
      const m = this.lacks(f, named, tx, ty);
      all++;
      if (m != null) {
        full++;
        most = Math.max(most, m);
      }
      if (f >= hi) break;
    }
    return full * 2 > all && most > 1e-6 ? most / HIGH : 0;
  }

  /** So many metres further back the lens would have in the picture, with hands and feet, whom the plan shows whole: the subject of the camera when one is named, or else
   *  everybody. Null when that frame is a close-up. What the plan cuts off at a side may be cut off here as well. */
  lacks(f, named, tx, ty) {
    const who = named.reduce((a, r) => (f >= r.from && f < r.till ? a | r.who : a), 0);
    const { eye, look, up } = filmed(this.camera(f), FLAT), right = cross(look, up), level = unit([-look[2], 0, look[0]]);
    const back = away(look), deeper = -dot(back, look), aside = [dot(back, right), dot(back, up)];
    let most = null;
    for (let i = 0; i < this.members.length; i++) {
      const r = who && !((who >> i) & 1) ? -1 : this.range(i, f);
      if (r < 0) continue;
      const root = this.root(i, r, f, this.spot), [x, z] = spotOn(FLAT, root[0], root[1]);
      const see = (side, high) => {
        const d = [x + side * level[0] - eye[0], high - eye[1], z + side * level[2] - eye[2]];
        return [dot(d, right), dot(d, up), dot(d, look)];
      };
      const middle = see(0, HIGH / 2);
      if (middle[2] < R || Math.abs(middle[0]) > PLANNED.tx * middle[2]) continue;
      if ([0, HIGH].some((high) => { const [, v, d] = see(0, high); return d < R || Math.abs(v) > PLANNED.ty * d; })) return null;
      if ([-R, R].some((side) => { const [h, , d] = see(side, HIGH / 2); return Math.abs(h) > PLANNED.tx * d; })) continue;
      most ??= 0;
      for (const side of [-WIDE * R, WIDE * R]) for (const high of [0, TALL * R + this.members[i].leap[f]]) {
        const p = see(side, high), d = p[2];
        if (d < 0.1) continue;
        for (const [c, slope, planned] of [[0, tx, PLANNED.tx], [1, ty, PLANNED.ty]]) {
          const v = Math.min(Math.abs(p[c]), MARGIN * planned * d), gain = MARGIN * slope * deeper + Math.sign(p[c]) * aside[c];
          if (v > MARGIN * slope * d && gain > 0.1 * slope) most = Math.max(most, (v - MARGIN * slope * d) / gain);
        }
      }
    }
    return most;
  }
}

/** When they come: a group that is known only while the song plays waits for a cut, unless the song has been wound. */
export class Entrance {
  constructor(score, wait = null) {
    this.score = score;
    this.wait = wait;
    this.heard = null;
  }

  /** Why the stage is not theirs at a moment; null when it is. Asked once in every frame. */
  due(t) {
    const wound = this.heard != null && Math.abs(t - this.heard) > 0.3;
    this.heard = t;
    if (wound) this.wait = 0;
    else this.wait ??= t > 1 ? this.score.next(t) : 0;
    return t < this.wait ? 'they wait for a cut' : this.score.active(t) ? null : 'none of them is on';
  }
}

// ---------------------------------------------------------------- the stage in a scene

/** The picture for which a camera is planned: 52 degrees high, as LENS in formation.py, and 16 to 9. */
const PLANNED = { tx: (Math.tan((26 * Math.PI) / 180) * 16) / 9, ty: Math.tan((26 * Math.PI) / 180) };
const MARGIN = 0.94; // of half the picture: beyond it nothing of them is wanted
const LOOKS = 96; // at a shot, about, before it is known how far back its lens has to stand

/** A stage: its mark, and which way its front looks, as an angle over the ground of the scene. */
export function staged(x, y, z, a) {
  return { x, y, z, a, right: [Math.sin(a), 0, -Math.cos(a)], front: [Math.cos(a), 0, Math.sin(a)], floor: () => y, fits: true };
}
const FLAT = staged(0, 0, 0, 0); // the ground is flat where they dance: the measure of a camera is the same in every scene
/** A place on the stage, given in standing heights, in the metres of the scene: [x, z]. */
export const spotOn = ({ x, z, right, front }, sx, sz) => [x + HIGH * (sx * right[0] + sz * front[0]), z + HIGH * (sx * right[2] + sz * front[2])];
/** And back: what of the scene is where on the stage. */
const onStage = ({ x, z, right, front }, px, pz) => [((px - x) * right[0] + (pz - z) * right[2]) / HIGH, ((px - x) * front[0] + (pz - z) * front[2]) / HIGH];
const CLEAR = 0.2; // m: no lens is nearer to the ground
/** Which way a lens goes back: along its look, but never into the ground. */
const away = (look) => (look[1] <= 0 ? look.map((v) => -v) : unit([-look[0], 0, -look[2]]));

/** The camera of a stage as Space.aim() wants it: {eye, look, up}, in the metres of the scene. `back`: so many standing heights it is moved back, and it is not turned for that. */
export function filmed(cam, stage, back = 0) {
  const { right, front, y } = stage;
  const [a, e, r] = [cam.yaw, clamp(cam.elevation, -89, 89), cam.roll].map((v) => (v * Math.PI) / 180);
  const [ax, az] = spotOn(stage, cam.aim[0], cam.aim[2]);
  const aim = [ax, y + HIGH * cam.aim[1], az];
  const far = HIGH * cam.range;
  const eye = aim.map((v, c) => v + far * (Math.cos(e) * (Math.sin(a) * right[c] + Math.cos(a) * front[c]) + (c === 1 ? Math.sin(e) : 0)));
  const ground = stage.floor(eye[0], eye[2]), over = eye[1] - ground;
  if (over < 2 * CLEAR) eye[1] = ground + CLEAR + Math.max(0, over) ** 2 / (4 * CLEAR); // it comes to rest there softly, without a jolt in the picture
  const look = unit(aim.map((v, c) => v - eye[c]));
  const side = unit([-look[2], 0, look[0]]);
  const high = [side[1] * look[2] - side[2] * look[1], side[2] * look[0] - side[0] * look[2], side[0] * look[1] - side[1] * look[0]];
  if (back > 0) {
    away(look).forEach((v, c) => (eye[c] += HIGH * back * v));
    eye[1] = Math.max(eye[1], stage.floor(eye[0], eye[2]) + CLEAR);
  }
  return { eye, look, up: high.map((v, c) => v * Math.cos(r) + side[c] * Math.sin(r)) };
}

/** What a camera in the scene is on the stage, the way back from filmed(): {yaw, elevation, roll, range, aim}. It is told from where the lens stands and looks: `aim` is
 *  the point of its look that is nearest to the one it was asked to look at. */
function measured({ eye, look, up }, asked, stage) {
  const [ax, az] = spotOn(stage, asked[0], asked[2]);
  const far = dot([ax - eye[0], stage.y + HIGH * asked[1] - eye[1], az - eye[2]], look);
  const [x, y, z] = eye.map((v, c) => v + far * look[c]), [sx, sz] = onStage(stage, x, z);
  const lift = Math.asin(clamp(-look[1], -1, 1));
  const [yaw, elevation, roll] = [Math.atan2(-dot(look, stage.right), -dot(look, stage.front)), lift, Math.atan2(dot(up, unit([-look[2], 0, look[0]])), up[1] / Math.cos(lift))].map((v) => (v * 180) / Math.PI);
  return { yaw, elevation, roll, range: far / HIGH, aim: [sx, (y - stage.y) / HIGH, sz] };
}

/** The great things of a scene as boxes, as Way.words() knows them. */
function great(s) {
  const { own } = s;
  const out = [];
  for (const item of [s.hero, s.crossing?.item]) if (item) out.push(...boxes(item, own.matters));
  for (const [at, name] of [[s.stand, s.thing], [s.stand0, s.from?.thing]]) if (at && own.forms[name]) out.push(...boxes({ parts: own.forms[name].parts, ...at, y: 0, size: 1 }, own.matters));
  return out;
}
const inside = (b, x, y, z, r) => [[b.ax, b.hx], [b.ay, b.hy], [b.az, b.hz]].every(([a, half]) => Math.abs((x - b.x) * a[0] + (y - b.y) * a[1] + (z - b.z) * a[2]) < half + r);

const MOMENTS = 10; // of a scene at which is asked who stands where
const FREE = 1.4; // m to either side of the way that Way keeps free

/** Where in a scene their stage is best: on her way, which has been kept free, its front towards where the camera comes from, turned until they and their camera
 *  stand in nothing great. `floor(x, z)`: how high the ground is. */
export function settled(score, way, s, floor) {
  const from = s.t, till = Math.max(from + 0.1, Math.min(s.end, way.duration, score.frames / FPS));
  const [feet, lenses] = [[], []];
  for (let k = 0; k < MOMENTS; k++) {
    const f = Math.min(score.frames - 1, lerp(from, till, (k + 0.5) / MOMENTS) * FPS);
    score.members.forEach((_, i) => {
      const r = score.range(i, f);
      if (r >= 0) feet.push([...score.root(i, r, f, new Float64Array(2))]);
    });
    const lens = score.camera(f);
    lenses.push({ ...lens, back: score.back(lens.shot, way.lens) });
  }
  const middle = [0, 1].map((c) => feet.reduce((a, p) => a + p[c], 0) / (feet.length || 1));
  const free = Array.from({ length: 25 }, (_, k) => lerp(from, till, k / 24)).flatMap((t) => [way.read(s, 'she', t, [0, 0, 0, 0, 0], 5), way.read(s, 'at', t)]);
  const stones = great(s);
  let best = null;
  for (const u of [0.5, 0.3, 0.7, 0.15, 0.85]) {
    const t = lerp(from, till, u);
    const [her, eye] = [way.read(s, 'she', t, [0, 0, 0, 0, 0], 5), way.read(s, 'at', t)];
    const front = Math.atan2(eye[2] - her[2], eye[0] - her[0]);
    for (const off of [0, 0.4, -0.4, 0.8, -0.8, 1.3, -1.3]) {
      const stage = staged(0, 0, 0, front + off);
      const [mx, mz] = spotOn(stage, middle[0], middle[1]);
      Object.assign(stage, { x: her[0] - mx, z: her[2] - mz, floor });
      stage.y = floor(stage.x, stage.z);
      let bad = 0, wild = 0, hidden = 0;
      for (const [x, z] of feet) {
        const [px, pz] = spotOn(stage, x, z);
        if ((s.small && Math.hypot(px - s.middle[0], pz - s.middle[1]) > s.round - R) || stones.some((b) => inside(b, px, stage.y + 2 * R, pz, R))) bad++;
        wild += clamp(Math.sqrt(free.reduce((a, q) => Math.min(a, (q[0] - px) ** 2 + (q[2] - pz) ** 2), Infinity)) - FREE, 0, 4);
      }
      for (const lens of lenses) {
        const { eye: e } = filmed(lens, stage, lens.back), [ax, az] = spotOn(stage, lens.aim[0], lens.aim[2]);
        const to = [ax - e[0], stage.y + HIGH * lens.aim[1] - e[1], az - e[2]];
        if (stones.some((b) => inside(b, ...e, 0.3) || meets(b, ...e, ...to) < 1)) hidden++;
      }
      if (bad || hidden) continue;
      const cost = (0.25 * wild) / (feet.length || 1) + 0.25 * Math.abs(off) + 0.2 * Math.abs(u - 0.5);
      if (best && cost >= best.cost) continue;
      best = Object.assign(stage, { cost });
    }
  }
  if (!best) return { fits: false };
  // The cheap samples rank possible places. Only the winner needs every frame, including a brief entrance and either side of each cut.
  if (s.small || stones.length) {
    const [lo, hi] = score.during(way, s);
    for (let f = lo; f < hi; f++) {
      const cam = score.camera(f), { eye } = filmed(cam, best, score.back(cam.shot, way.lens));
      for (let i = 0; i < score.members.length; i++) {
        const r = score.range(i, f);
        if (r < 0) continue;
        const p = score.root(i, r, f, score.spot), [x, z] = spotOn(best, p[0], p[1]);
        const y = floor(x, z) + 2 * R;
        if ((s.small && Math.hypot(x - s.middle[0], z - s.middle[1]) > s.round - R) ||
            stones.some((b) => inside(b, x, y, z, R) || meets(b, ...eye, x - eye[0], y - eye[1], z - eye[2]) < 1)) {
          best.fits = false;
          return best;
        }
      }
    }
  }
  return best;
}

const CLOSE = 0.05; // m before the lens nothing is seen
const LOW = 0.13; // m: what is no higher lies on the ground, and hides nobody
const EDGES = Array.from({ length: 8 }, (_, i) => [1, 2, 4].filter((b) => !(i & b)).map((b) => [i, i | b])).flat();
const corners = new Float64Array(24); // of the box that is looked at: right, up and away from the lens
const along = (b, c) => Math.abs(b.ax[c]) * b.hx + Math.abs(b.ay[c]) * b.hy + Math.abs(b.az[c]) * b.hz;
const tall = (b) => along(b, 1);
const reach = (item, stones) => Math.max(...stones.map((b) => Math.hypot(b.x - item.x, b.z - item.z) + Math.hypot(along(b, 0), along(b, 2)))); // over the ground

/** A thing as boxes; one that moves as a single one with room for its way, see moved() in space.js. */
function solid(item, matters) {
  const all = boxes(item, matters, true);
  if (!item.moves || !all.length) return all;
  const low = Math.min(...all.map((b) => b.y - tall(b))), top = Math.max(...all.map((b) => b.y + tall(b)));
  const r = reach(item, all) + (/toppling|swinging/.test(item.moves.kind) ? top - low : 0);
  return [{ x: item.x, y: (low + top) / 2, z: item.z, ax: [1, 0, 0], ay: [0, 1, 0], az: [0, 0, 1], hx: r, hy: (top - low) / 2 + 0.25, hz: r }];
}

/** Whether a box stands before one of them. `rects`: of each the part of the picture that it takes, as slopes left, right, bottom and top, and how far away it is. */
function before(b, { eye, look, right, up, rects, deep }, tx) {
  const { ax, ay, az, hx, hy, hz } = b;
  const px = b.x - eye[0], py = b.y - eye[1], pz = b.z - eye[2];
  const d = px * look[0] + py * look[1] + pz * look[2], da = dot(ax, look) * hx, db = dot(ay, look) * hy, dc = dot(az, look) * hz;
  const thick = Math.abs(da) + Math.abs(db) + Math.abs(dc);
  if (d + thick < CLOSE || d - thick >= deep) return false;
  const x = px * right[0] + py * right[1] + pz * right[2], xa = dot(ax, right) * hx, xb = dot(ay, right) * hy, xc = dot(az, right) * hz;
  if (Math.abs(x) - Math.abs(xa) - Math.abs(xb) - Math.abs(xc) > tx * Math.min(d + thick, deep)) return false;
  const y = px * up[0] + py * up[1] + pz * up[2], ya = dot(ax, up) * hx, yb = dot(ay, up) * hy, yc = dot(az, up) * hz;
  for (let i = 0; i < 8; i++) {
    const a = i & 1 ? 1 : -1, c = i & 2 ? 1 : -1, e = i & 4 ? 1 : -1;
    corners[i * 3] = x + a * xa + c * xb + e * xc;
    corners[i * 3 + 1] = y + a * ya + c * yb + e * yc;
    corners[i * 3 + 2] = d + a * da + c * db + e * dc;
  }
  for (let n = 0; n < rects.length; n += 5) {
    const far = rects[n + 4];
    if (d - thick >= far) continue;
    let x0 = Infinity, x1 = -Infinity, y0 = Infinity, y1 = -Infinity; // of what of it is between the lens and this one
    for (const [i, j] of EDGES) {
      const p = corners[i * 3 + 2], q = corners[j * 3 + 2];
      if (Math.max(p, q) < CLOSE || Math.min(p, q) > far) continue;
      for (let k = 0; k < 2; k++) {
        const at = clamp(k ? q : p, CLOSE, far), u = p === q ? k : (at - p) / (q - p);
        const h = lerp(corners[i * 3], corners[j * 3], u) / at, v = lerp(corners[i * 3 + 1], corners[j * 3 + 1], u) / at;
        if (h < x0) x0 = h;
        if (h > x1) x1 = h;
        if (v < y0) y0 = v;
        if (v > y1) y1 = v;
      }
    }
    if (x0 < rects[n + 1] && x1 > rects[n] && y0 < rects[n + 3] && y1 > rects[n + 2]) return true;
  }
  return false;
}

/** Tells of a thing whether it may stand where it is in a scene with them: on nobody's way over the stage, and never between the lens, where it really stands on this
 *  screen, and anybody in the picture. All that is asked of the score is reckoned once for a scene. */
export function clearing(score, way, s, stage) {
  const [lo, hi] = score.during(way, s), { tx, ty } = way.lens;
  const looks = [], trail = [], stood = [], cam = {};
  for (let f = lo; f < hi; f++) {
    score.camera(f, cam);
    const { eye, look, up } = filmed(cam, stage, score.back(cam.shot, way.lens));
    const right = cross(look, up), level = unit([-look[2], 0, look[0]]), rects = [];
    let deep = 0;
    score.members.forEach((m, i) => {
      const r = score.range(i, f);
      if (r < 0) return;
      const root = score.root(i, r, f, score.spot), [x, z] = spotOn(stage, root[0], root[1]), y = stage.floor(x, z);
      if (!stood[i] || Math.hypot(stood[i][0] - x, stood[i][2] - z) > 0.1) trail.push((stood[i] = [x, y, z, R]));
      let x0 = Infinity, x1 = -Infinity, y0 = Infinity, y1 = -Infinity, far = 0;
      for (const side of [-WIDE * R, WIDE * R]) for (const high of [0, TALL * R + m.leap[f]]) {
        const p = [x + side * level[0] - eye[0], y + high - eye[1], z + side * level[2] - eye[2]];
        const d = dot(p, look), h = dot(p, right) / Math.max(0.1, d), v = dot(p, up) / Math.max(0.1, d);
        x0 = Math.min(x0, h);
        x1 = Math.max(x1, h);
        y0 = Math.min(y0, v);
        y1 = Math.max(y1, v);
        far = Math.max(far, d);
      }
      if (far < 0.1 || x1 < -tx || x0 > tx || y1 < -2 * ty || y0 > 2 * ty) return; // above and below the free part of the screen the picture goes on
      rects.push(Math.max(x0, -tx), Math.min(x1, tx), y0, y1, far);
      deep = Math.max(deep, far);
    });
    if (rects.length) looks.push({ eye, look, right, up, rects, deep });
  }
  return (item) => {
    const stones = solid(item, s.own.matters);
    if (!stones.length) return true;
    if (way.meets(trail, stones, item.x, item.z, reach(item, stones))) return false;
    const high = stones.filter((b) => b.y + tall(b) > stage.floor(b.x, b.z) + LOW);
    return !looks.some((l) => high.some((b) => before(b, l, tx)));
  };
}

// ---------------------------------------------------------------- the words

const BEFORE = 0.6; // s before it is sung a line may be read
/** The lines of a song for the pictures of a group. A place in the scene would be out of the picture at the next cut: so they go with the lens, one at a time. */
export function captions(boards) {
  const all = boards.filter((b) => !b.call).sort((a, b) => a.t0 - b.t0).map((b) => ({ ...b, held: true, on: 'float', curve: 0, scatter: null }));
  let free = -Infinity;
  all.forEach((b, i) => {
    const next = all[i + 1]?.t0 ?? Infinity;
    b.shown = Math.max(b.t0 - BEFORE, free);
    b.till = free = Math.max(b.shown + 0.1, Math.min(b.t1 + 0.5, next - 0.1));
  });
  return all;
}

// ---------------------------------------------------------------- the drops

const ATLAS = 1536; // points on a side of the picture that they share
const LENS = 2.4; // m before the lens the words stand
const SHUT = { k: 0, jaw: 0, width: 0, round: 0, teeth: 0, open: 0 };
const SOFT = 0.045; // of its width: the edge of a shadow
const WEAR = ['ribbon', 'headphones', 'starpin', 'beret', 'choker', 'flowerpin', 'beanie', 'halo', 'bucket', 'earmuffs', 'tie', 'antenna', 'flowercrown']; // of wardrobe.js; one each
const hash = (s) => [...s].reduce((h, c) => Math.imul(h ^ c.codePointAt(0), 16777619), 2166136261) >>> 0;
const hex = (c) => `#${c.map((v) => Math.round(clamp(v, 0, 1) * 255).toString(16).padStart(2, '0')).join('')}`;

/** Which small thing each of them wears: it follows from the id, and no two have the same. */
export function worn(ids) {
  const free = [...WEAR];
  return ids.map((id) => free.splice(hash(id) % free.length, 1)[0]);
}
/** The three colours of a drop, from the one that is its own. */
export const palette = (c) => [c.map((v) => lerp(v, 1, 0.52)), c, c.map((v, k) => lerp(v, c[(k + 1) % 3], 0.4))].map(hex);

// Of the strokes of a body: how many a side has, with those of the hand as its last ones, and with which of these thumb, index, middle, ring and little finger end.
const SIDE = LIMBS / 2, HAND = 15, ENDS = [14, 12, 9, 6, 3];

export class Troupe {
  /** `painter`: the one that paints her in a space; `make(painter, id, palette)` gives a Velody that is painted by it; `her`: where in the picture of the painter
   *  she stands, {x, y, r}. `wait`: until when they stay away, see Entrance. */
  constructor(score, painter, make, her, wait = null) {
    Object.assign(this, { score, painter, her, gl: painter.gl });
    this.entrance = new Entrance(score, wait);
    this.safety = 0; // standing heights by which the lens stands further back than planned
    this.hush = {};
    this.here = [];
    this.t = null;
    this.clock = this.tick = this.grid = 0;
    this.lens = {};
    const wear = worn(score.members.map((m) => m.id));
    this.parts = score.members.map((m, i) => {
      const v = make(painter, m.id, palette(m.accent));
      painter.crowd.delete(v); // it has a row of the painter, but is not in the picture of her
      v.mood = 'dance';
      v.place(her.x, her.y, her.r, true);
      v.body.grown.fill(1);
      const look = `+${wear[i]} ${m.tint}`;
      v.wardrobe.prepare([look], score.frames / FPS); // drawn now, and kept for the whole song: whoever comes with a cut has it on
      v.wardrobe.do(look);
      for (const w of v.wardrobe.worn) w.k = 1; // it does not grow on them
      const bends = m.bends && new Float32Array(JOINTS);
      v.act = { pose: new Float32Array(SIZE), trunk: 1, head: 1, armL: 1, armR: 1, legs: 1, limbs: WHOLE, detail: bends && { bends } };
      v.dancer = { score: true, hands: null, fingers: m.tips && new Float32Array(2 * TIPS), at: () => true, spare: () => null }; // for Velody.frame(): the steps and all their detail are in `act`; the fingers are read from here
      return { id: m.id, m, i, v, x: 0, y: 0, z: 0, far: 0, owed: 0, fresh: true, due: false, seen: false, painted: false, sings: false, side: 0, k: -1, scale: 0, px: 0, card: null };
    });
    const { gl } = this;
    this.into = gl.createFramebuffer();
    this.picture = gl.createTexture();
    gl.activeTexture(gl.TEXTURE10); // the unit of the picture of her, which is bound anew for every card
    gl.bindTexture(gl.TEXTURE_2D, this.picture);
    for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, ATLAS, ATLAS);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.into);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.picture, 0);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  dispose() {
    for (const p of this.parts) p.v.dispose();
    this.gl.deleteFramebuffer(this.into);
    this.gl.deleteTexture(this.picture);
  }

  /** The programs are those with which she is painted. */
  ready() {
    const { painter } = this;
    return !painter.lost && painter.ready(painter.programs[0]) && painter.mask.ready();
  }

  /** The stage is not theirs: when it is again they stand at once as they are to stand. True when it was theirs until now. */
  rest() {
    const was = this.t != null;
    this.t = null;
    return was;
  }

  /** In which scene they are. A scene gives way to the next one at a cut, when there is one near; `built(scene)` tells whether it can be drawn. */
  scene(way, t, built) {
    const s = way.scene(t), prev = way.scenes[s.k - 1], next = way.scenes[s.k + 1];
    if (next && t >= this.score.near(s.end) && built(next)) return next;
    return prev && t < this.score.near(s.t) && built(prev) ? prev : s;
  }

  /** `free` {tx, ty}: the part of the screen that is theirs, as slopes. */
  camera(t, stage, free) {
    const cam = this.score.camera(t * FPS, this.lens);
    this.safety = this.score.back(cam.shot, free);
    return filmed(cam, stage, this.safety);
  }

  /** Every one of them at a moment. `clock`: the one by which she lives; `lens` {tx, ty, shift}; `points` of the screen for a metre that is a metre away. */
  move({ t, dt, clock, sig, step, stage, layer, lens, points }) {
    const { score, here, her, painter } = this;
    const f = t * FPS, shot = score.segment(f);
    const wound = this.t == null || Math.abs(t - this.t - dt) > 0.3, cut = shot !== this.shot;
    Object.assign(this, { t, shot, stage });
    this.clock = Math.max(this.clock, clock);
    this.tick++;
    Object.assign(this.hush, sig, { lips: SHUT, line: -1, voice: 0, mic: 0 });
    const voices = score.voices(f);
    const { eye, look, up } = layer.cam, { right } = layer;
    here.length = 0;
    for (const p of this.parts) {
      p.due = p.seen = false;
      const r = score.range(p.i, f);
      if (r >= 0) {
        const root = score.root(p.i, r, f, score.spot);
        [p.x, p.z] = spotOn(stage, root[0], root[1]);
        p.y = stage.floor(p.x, p.z);
        p.r = r;
        const d = [p.x - eye[0], p.y + 1.6 * R - eye[1], p.z - eye[2]];
        const far = (p.far = dot(d, look));
        p.seen = far > 0.35 && Math.abs(dot(d, right)) < far * lens.tx + 2 * R && Math.abs(dot(d, up)) < far * lens.ty * (1 + Math.abs(lens.shift)) + 2.6 * R;
      }
      if (p.seen) here.push(p);
      else p.fresh = true;
    }
    const need = here.length <= 4 ? 2 : here.length <= 9 ? 3 : 4;
    const side = (this.grid = wound || cut ? need : Math.max(this.grid, need)), cell = ATLAS / side; // within a shot nobody becomes coarse and fine again as others pass the edge of the picture
    const turns = step >= MIDDLE && dt < 0.024 ? 2 : 1; // at sixty pictures a second each is painted as often as its table has a row, half of them now and half in the next
    here.forEach((p, k) => {
      p.owed = Math.min(0.25, p.owed + dt);
      const other = p.side !== side || p.k !== k;
      p.due = wound || cut || p.fresh || other || (this.tick + k) % turns === 0;
      if (!p.due) return;
      const scale = (1.2 * R * points * (step > 4 ? 0.8 : 1)) / p.far / her.r;
      if (wound || cut || p.fresh || scale > p.scale || scale < p.scale - 0.2) p.scale = clamp(Math.ceil(scale * 8) / 8, 0.125, 1); // it grows at once and shrinks late, as Painter.seen()
      Object.assign(p, { side, k, px: Math.min(cell, p.scale * painter.w) });
      const { v } = p, { body, act, dancer } = v;
      score.pose(p.i, p.r, f, act.pose);
      if (dancer.fingers) score.tips(p.i, p.r, f, dancer.fingers);
      if (act.detail) score.bends(p.i, p.r, f, act.detail.bends);
      const to = [eye[0] - p.x, 0, eye[2] - p.z];
      body.view = -Math.atan2(dot(to, stage.right), dot(to, stage.front)); // each is seen from where the lens is, not from the front
      dancer.learnedAt = t;
      if (wound || cut || p.fresh) body.clearance?.reset();
      const anew = wound || p.fresh;
      if (anew) {
        p.owed = dt;
        v.interim = 0;
        body.aim(v.under, act);
        body.pose.set(body.goal);
        body.speed.fill(0);
      }
      if (anew || cut) for (let n = 0; n < 16; n++) body.solve(0); // she turns only so far in one picture; after a cut she has turned already
      if (anew) body.project(v.frameM, v.pos.x, v.pos.y, act, 1, v.color, null, dancer.fingers, v.rim); // a second for the fingers, which else would open before our eyes
      const sings = ((voices >> p.i) & 1) === 1; // while nobody is named nobody sings
      const full = anew || sings || v.how.lips.k > 0.02 || p.owed > 0.08 || (this.tick + k) % 3 === 0; // the liquid of those who only dance has fewer steps, once their lips are closed
      v.dances = 1;
      body.dress.foot = p.m.shoe; // the wardrobe takes it off again in every frame
      v.frame(this.clock, p.owed, sings ? sig : this.hush, !full);
      if (full) p.owed = 0;
      p.sings = sings;
      p.fresh = false;
    });
  }

  /** Those who have moved, each into its own field. The painter's own picture and size stay as they were. */
  paint() {
    const { gl, painter, here } = this;
    painter.tailor.sew();
    if (!here.some((p) => p.due)) return;
    const ring = here[0].v.rim.length;
    gl.activeTexture(gl.TEXTURE0);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, ring, painter.rings.length / ring, gl.RED, gl.FLOAT, painter.rings);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.into);
    gl.disable(gl.DEPTH_TEST);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    gl.enable(gl.SCISSOR_TEST);
    gl.clearColor(0, 0, 0, 0);
    const { dpr } = painter;
    for (const p of here) {
      if (!p.due) continue;
      const cell = ATLAS / p.side, [x, y] = this.field(p);
      gl.viewport(x, y, p.px, p.px);
      gl.scissor(x, y, cell, cell);
      gl.clear(gl.COLOR_BUFFER_BIT);
      painter.dpr = p.px / painter.w;
      p.v.wardrobe.build(this.clock); // all that are painted here have one buffer for what they wear
      painter.draw([p.v]);
      p.painted = true;
    }
    painter.dpr = dpr;
    gl.disable(gl.SCISSOR_TEST);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  field({ side, k }) {
    const cell = ATLAS / side;
    return [(k % side) * cell, Math.floor(k / side) * cell];
  }

  /** Which part of the shared picture shows the box [x0, y0, x1, y1] of a stage of the painter. */
  part(p, [x0, y0, x1, y1]) {
    const [x, y] = this.field(p), size = this.painter.w, k = p.px / size;
    return [x + x0 * k, y + (size - y1) * k, x + x1 * k, y + (size - y0) * k].map((v) => v / ATLAS);
  }

  /** The first measured frame is already on the floor. A member's entrance is in the trajectory, not a second animation. */
  lay(p, card, weather) {
    const m = R / this.her.r;
    const aloft = p.v.airborne * m, { sun, strong } = weather;
    const wide = Math.hypot(...card.x), high = Math.hypot(...card.y);
    const foot = [p.x, p.y + 0.012, p.z];
    const under = { at: foot, x: [2.7 * R, 0, 0], y: [0, 0, 2.7 * R], dark: 0.5 * (1 - smooth(aloft / (1.6 * R))), soft: 0 };
    card.fall = [under];
    const low = Math.hypot(sun[0], sun[2]) || 1e-6;
    const dark = clamp(strong * 0.8, 0, 0.55) * smooth((sun[1] - 0.12) / 0.2);
    if (dark > 0.02) { // her outline, laid away from the sun
      const reach = Math.min(2.2, low / sun[1]);
      const away = [-sun[0] / low, -sun[2] / low];
      let across = [-away[1], away[0]];
      if (across[0] * card.x[0] + across[1] * card.x[2] < 0) across = across.map((v) => -v);
      const aside = ((card.at[0] - p.x) * card.x[0] + (card.at[2] - p.z) * card.x[2]) / wide, up = (card.at[1] - p.y) * reach;
      card.fall.push({ at: [p.x + across[0] * aside + away[0] * up, p.y + 0.015, p.z + across[1] * aside + away[1] * up], x: [across[0] * wide, 0, across[1] * wide],
        y: [away[0] * high * reach, 0, away[1] * high * reach], dark, soft: SOFT });
    }
    p.card = card;
    return card;
  }

  /** The light that comes from them: [x, y, z] in their middle, and its colour. From those who sing, when one knows them. */
  light() {
    const { here, stage } = this;
    const list = here.some((p) => !p.sings) && here.some((p) => p.sings) ? here.filter((p) => p.sings) : here;
    if (!list.length) return { at: [stage.x, stage.y + 2 * R, stage.z], color: [0, 0, 0] };
    const mean = (of) => list.reduce((a, p) => a + of(p), 0) / list.length;
    return { at: [mean((p) => p.x), mean((p) => p.y) + 2 * R, mean((p) => p.z)], color: [0, 1, 2].map((c) => mean((p) => p.m.accent[c] ** 2.2)) };
  }

  /** On which side of the picture the words of this shot stand: above, 1, unless there the faces are. `ty`: half the free height, as a slope. */
  side(tx, ty) {
    const { score, stage, shot, known } = this;
    if (known?.shot === shot && known.stage === stage && known.tx === tx && known.ty === ty) return known.side;
    const lo = score.cuts[shot], hi = (score.cuts[shot + 1] ?? score.frames) - 1;
    let above = 0, below = 0;
    for (let k = 0; k < 8; k++) {
      const f = lerp(lo, hi, (k + 0.5) / 8);
      const { eye, look, up } = filmed(score.camera(f), stage, score.back(shot, { tx, ty }));
      for (const p of this.parts) {
        const r = score.range(p.i, f);
        if (r < 0) continue;
        const root = score.root(p.i, r, f, score.spot), [x, z] = spotOn(stage, root[0], root[1]);
        const d = [x - eye[0], stage.y + 2 * R - eye[1], z - eye[2]], far = dot(d, look);
        if (far < R || Math.abs(d[0] * -look[2] + d[2] * look[0]) > far * tx + R) continue;
        const v = dot(d, up) / far / ty;
        if (v > 0.3 && v < 1.2) above++;
        else if (v < -0.3 && v > -1.2) below++;
      }
    }
    this.known = { shot, stage, tx, ty, side: above > below ? -1 : 1 };
    return this.known.side;
  }

  /** Holds a line that verses.js has laid before the lens: in the free part of the picture, as large as fits there. Returns what Space.rest() has to know of it. */
  hold(sheet, { cam: { eye, look, up }, right }, tx, ty) {
    const { board: b, ink } = sheet;
    if (sheet.model !== sheet.set) sheet.laid = { k: sheet.k, H: sheet.H }; // it has been laid anew
    const { k: px, H } = sheet.laid;
    const high = (b.h * b.fit) / px, middle = H - b.y0 / px - high / 2;
    const [x0, x1] = [ink.x0, ink.x1], wide = Math.max(1, x1 - x0);
    const k = (LENS * Math.min((1.8 * tx) / wide, (0.36 * ty) / high));
    const rise = this.side(tx, ty) * (0.95 * ty * LENS - (high * k) / 2);
    const at = eye.map((v, c) => v + look[c] * LENS + up[c] * rise);
    const x = (x0 + x1) / 2;
    sheet.model = sheet.set = new Float32Array([...right.map((v) => v * k), 0, ...up.map((v) => -v * k), 0, ...look.map((v) => -v * k), 0, ...at.map((v, c) => v - right[c] * k * x + up[c] * k * middle), 1]);
    // Verses.draw() reckons from these where the lens is before the letters: straight before the middle, and as far below it as the line is above.
    Object.assign(sheet, { k, H: middle + rise / k + eye[1] / k, n: [0, 1], r: [1, 0], far: LENS });
    b.x = eye[0];
    b.z = eye[2] - LENS;
    return { at, half: [(wide * k) / 2, (high * k) / 2], metre: LENS / 8 };
  }

  /** For whoever measures: what was drawn last, not what was asked for. Places on the stage in standing heights.
   *  `camera`: as it stood, with {aim, shot, safety}: `safety` is by how much it stood further back than the package says, for this screen. Of each in `cast`: `root` on
   *  the stage; `pose` the bones as the body held them, behind its springs, in its own frame; `view` how
   *  far it was turned for the lens; `screen` every joint of body.js (tipL and tipR are the palms, handL and handR the wrists) and `fingers` {L, R}, the ends of thumb to
   *  little finger, all [x, y, radius] in points of a picture of w x h; `feet` of the left and the right foot [x, height of the sole over the floor, z];
   *  `wave` how far chest, back, waist and hips are to the right of its middle in the picture. These are null for whom nobody sees. */
  state(layer, w, h) {
    const { t, shot, stage, score, parts, her, lens } = this;
    if (t == null) return null;
    const { view, cam } = layer, m = R / her.r;
    const wide = (Math.hypot(view[0], view[4], view[8]) / 2) * w; // points for a metre that is a metre away; the other axis has the shift of the lens in it
    const spot = ({ card: { axes: [X, Y], mine } }, q) => {
      const dx = (q.x - her.x) * m, dy = (her.y - q.y) * m;
      return [mine.x + X[0] * dx + Y[0] * dy, mine.y + X[1] * dx + Y[1] * dy, mine.z + X[2] * dx + Y[2] * dy];
    };
    const show = (p, q) => {
      const a = spot(p, q);
      const [x, y, d] = [0, 1, 3].map((r) => view[r] * a[0] + view[4 + r] * a[1] + view[8 + r] * a[2] + view[12 + r]);
      return [((x / d + 1) / 2) * w, ((1 - y / d) / 2) * h, ((q.r * m) / d) * wide];
    };
    const fingers = (p, i) => ENDS.map((n) => {
      const { strokes } = p.v.body, k = ((i + 1) * SIDE - HAND + n) * 8 + 4;
      return show(p, { x: strokes[k], y: strokes[k + 1], r: strokes[k + 3] });
    });
    const foot = (p, name) => {
      const { at } = p.v.body, heel = at[`foot${name}`], toe = at[`toe${name}`];
      const a = spot(p, heel), b = spot(p, toe);
      const to = unit([cam.eye[0] - p.x, 0, cam.eye[2] - p.z]), deep = heel.z * heel.s * m; // the card is flat, the leg was not
      const [x, z] = [a[0] + to[0] * deep, a[2] + to[2] * deep];
      const [sx, sz] = onStage(stage, x, z);
      return [sx, (Math.min(a[1] - heel.r * m, b[1] - toe.r * m) - stage.floor(x, z)) / HIGH, sz];
    };
    return { t, frame: Math.floor(t * FPS), shot, stage: { x: stage.x, y: stage.y, z: stage.z, a: stage.a }, camera: { ...measured(cam, lens.aim, stage), shot: lens.shot, safety: this.safety },
      cast: parts.map((p) => {
        const on = score.range(p.i, t * FPS) >= 0, seen = p.seen && p.painted, { body } = p.v;
        return { id: p.id, on, root: on ? onStage(stage, p.x, p.z) : null, seen, sings: seen && p.sings, view: body.view, pose: [...body.pose], px: p.px,
          screen: seen ? Object.fromEntries(LANDMARKS.map((n) => [n, show(p, body.at[n])])) : null,
          fingers: seen ? { L: fingers(p, 0), R: fingers(p, 1) } : null,
          feet: seen ? [foot(p, 'L'), foot(p, 'R')] : null,
          wave: seen ? ['chest', 'back', 'waist', 'hips'].map((n) => ((body.at[n].x - her.x) * m) / HIGH) : null };
      }) };
  }
}
