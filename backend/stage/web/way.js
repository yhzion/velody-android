// The one take of a song: where the camera is at every moment from the first bar to the last, where the words stand, where Velody is, and where
// the things of every scene are. All of it is worked out ahead, as tables over the song's time; whoever asks for a moment gets it, whether the
// song came there by itself, was wound there, or the page has just been opened. This file knows no page and no graphics card.
//
// The take is a chain of scenes. Each has a measure and a "down" of its own: the next scene lies inside, around, on, under or on the wall of a
// thing of the one before, so a link is no cut and no trick but a place the camera goes through. What a scene is to its neighbour is one matrix
// (size, turn, shift). The tables of a scene reach over its ends with what its neighbours do, in its own measure; smoothing them is linear, so
// both sides of a link get the very same camera.
import { boxes, chance, hills, meets } from './forms.js';

export const RATE = 30; // moments a second in the tables
export const LINKS = ['into', 'out', 'onto', 'lift', 'under', 'tilt'];
const TAU = Math.PI * 2;
const EYE = 1.65; // m over the ground
const CLEAR = 1.4; // m to either side of the way that stay free
const PAD = 5; // s that a table reaches into the neighbours
const DOOR = 7; // m; how wide the opening is, seen from inside
const QUICK = 60; // degrees in a second, at most, that the camera turns
const ZOOM = 1.35; // how many times e the measure changes in a second, at most, on the way through a link
const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
const lerp = (a, b, t) => a + (b - a) * t;
const smooth = (t) => (t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t));
const turned = (a) => a - TAU * Math.round(a / TAU); // the same angle, -PI..PI
const cross3 = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const unit = (v) => {
  const l = Math.hypot(...v) || 1;
  return v.map((x) => x / l);
};

/** How the camera goes through a scene: its height at the beginning and the end, how much the way turns, and how fast. */
const MOVES = {
  walk: [EYE, EYE, 0.35, 1], glide: [1.9, 2.2, 0.6, 1.1], low: [0.7, 0.85, 0.4, 0.9], rise: [1.6, 4.6, 0.7, 1], sink: [4.8, 1.7, 0.6, 1], high: [4.4, 4.8, 0.5, 1.1], fly: [3.2, 6.5, 0.8, 1.35], push: [1.8, 1.6, 0.05, 0.75],
  still: [1.7, 1.7, 0.08, 0.35], orbit: [1.7, 2.7, 2.6, 1.05],
};
export const WAYS = Object.keys(MOVES);

/** The lens for a screen: half its height and half its width, as slopes. */
export function lens(w, h) {
  const tall = w / h < 0.8;
  const ty = Math.tan(((tall ? 66 : 52) * Math.PI) / 360);
  return { ty, tx: (ty * w) / h };
}

/** Each number of a table becomes the mean of its neighbours, weighted like a bell: no jerk is left in it. */
function eased(from, width, sigma) {
  const n = from.length / width;
  const reach = Math.ceil(sigma * RATE * 2.6);
  const bell = Float64Array.from({ length: reach + 1 }, (_, k) => Math.exp(-0.5 * (k / (sigma * RATE)) ** 2));
  const all = bell.reduce((a, b, k) => a + (k ? 2 * b : b), 0);
  const out = new Float64Array(from.length);
  for (let i = 0; i < n; i++) for (let c = 0; c < width; c++) {
    let s = from[i * width + c] * bell[0];
    for (let k = 1; k <= reach; k++) s += (from[Math.max(0, i - k) * width + c] + from[Math.min(n - 1, i + k) * width + c]) * bell[k];
    out[i * width + c] = s / all;
  }
  return out;
}

// ---------------------------------------------------------------- from one measure to another

/** A place of the next scene in the one before it: p -> t + s * (p.x * x + p.y * y + p.z * z); x, y, z are unit vectors. */
class Fit {
  constructor(s, x, y, t) {
    Object.assign(this, { s, x, y, z: cross3(x, y), t });
  }

  point(p, out = [0, 0, 0]) {
    const { s, x, y, z, t } = this;
    const [a, b, c] = p;
    for (let k = 0; k < 3; k++) out[k] = t[k] + s * (a * x[k] + b * y[k] + c * z[k]);
    return out;
  }

  turn(p, out = [0, 0, 0]) {
    const { x, y, z } = this;
    const [a, b, c] = p;
    for (let k = 0; k < 3; k++) out[k] = a * x[k] + b * y[k] + c * z[k];
    return out;
  }

  back(p, out = [0, 0, 0]) {
    const { s, x, y, z, t } = this;
    const d = [p[0] - t[0], p[1] - t[1], p[2] - t[2]];
    const dot = (v) => (d[0] * v[0] + d[1] * v[1] + d[2] * v[2]) / s;
    [out[0], out[1], out[2]] = [dot(x), dot(y), dot(z)];
    return out;
  }

  unturn(p, out = [0, 0, 0]) {
    const dot = (v) => p[0] * v[0] + p[1] * v[1] + p[2] * v[2];
    [out[0], out[1], out[2]] = [dot(this.x), dot(this.y), dot(this.z)];
    return out;
  }
}
const level = (a) => [Math.cos(a), 0, Math.sin(a)];
const UP = [0, 1, 0];

export class Way {
  /** `scenes`: [{t, end, energy, move, link, thing, hole, top, words, set, ...}]: `link` is how the camera leaves it, `thing` the form through or onto which,
   *  or out of which it goes, with its opening `hole` {x, y, z, w, h} or its upper side `top` {y, r}; `lines`: [{n, t, end, chars, on, long}]; `screen`: {w, h};
   *  `seed`: the song. `old`: the way so far: scenes that begin before second `keep` stay as they are. */
  constructor({ music, scenes, lines, screen, seed }, old = null, keep = 0) {
    Object.assign(this, { seed, screen });
    this.beats = music.beats;
    this.duration = Math.max(8, music.duration || 240);
    this.lens = lens(screen.w, screen.h);
    const kept = old ? old.scenes.filter((s) => s.t < keep) : [];
    const last = kept.at(-1);
    this.scenes = [...kept, ...scenes.filter((s) => !last || s.t >= Math.max(last.end - 1, keep)).map((s) => ({ ...s }))];
    this.lines = lines;
    this.scenes.forEach((s, k) => (s.k = k));
    this.cuts(kept.length);
    for (const s of this.scenes.slice(kept.length)) this.route(s);
    const from = Math.max(0, kept.length - 1); // the last that is kept gets its new neighbour's tail; what it does itself does not change
    for (let k = from; k < this.scenes.length - 1; k++) if (k >= kept.length - 1) this.fit(k);
    for (const s of this.scenes.slice(kept.length)) this.travel(s);
    for (const s of this.scenes.slice(from)) this.place(s);
    for (const s of this.scenes.slice(kept.length)) this.turns(s);
    for (const s of this.scenes.slice(kept.length)) this.great(s);
    for (const s of this.scenes.slice(kept.length)) this.words(s);
    for (const s of this.scenes.slice(from)) this.gaze(s);
    for (const s of this.scenes.slice(from)) this.look(s);
    for (const s of this.scenes.slice(kept.length)) for (const b of s.boards) b.fit = this.fits(s, b);
    for (const s of this.scenes.slice(kept.length)) this.tidy(s);
    for (const s of this.scenes.slice(from)) this.lead(s);
    for (const s of this.scenes.slice(from)) this.her(s);
  }

  // ---------------------------------------------------------------- when

  /** The moment of every link: on a beat, after the last word before it and not long after the next line has begun. */
  cuts(first) {
    const { scenes, lines } = this;
    const beats = this.beats?.beats ?? [];
    for (let k = Math.max(1, first); k < scenes.length; k++) {
      const s = scenes[k];
      const before = lines.filter((l) => l.t < s.t - 0.35).at(-1);
      const after = lines.find((l) => l.t >= s.t - 0.35);
      const free = before ? (before.chars?.at(-1) ?? before.end) + 0.5 : -1;
      let t = Math.max(s.t, free);
      if (after) t = Math.min(t, Math.max(free, after.t + 0.5));
      const on = beats.filter((b) => b >= t - 0.12 && b < t + 0.75)[0];
      s.t = Math.round((on ?? t) * RATE) / RATE; // the tables of all scenes have the same moments
    }
    scenes.forEach((s, k) => (s.end = scenes[k + 1]?.t ?? Math.ceil((this.duration + 5) * RATE) / RATE));
    for (const s of scenes) if (!s.boards) s.lines = lines.filter((l) => l.t >= s.t - 0.62 && l.t < s.end - 0.62);
  }

  // ---------------------------------------------------------------- the way over the ground of one scene

  speed(s) {
    return lerp(1.1, 2.1, s.energy) * (MOVES[s.move]?.[3] ?? 1);
  }

  /** The line on the ground, a quarter of a metre from point to point. Every scene begins at 0 0 and goes along x. */
  route(s) {
    const r = (n) => chance(this.seed, s.k * 7 + n, 77);
    const [, , bend] = MOVES[s.move] ?? MOVES.glide;
    s.v = this.speed(s);
    s.side = r(1) < 0.5 ? 1 : -1; // the way turns to this side; what matters most stands there
    const long = Math.max(5, s.v * (s.end - s.t) * (s.link && s.k < this.scenes.length - 1 ? 0.8 : 0.95));
    const open = bend * s.side * lerp(0.75, 1.25, r(2)) * clamp(long / 24, 0.45, s.move === 'orbit' ? 1.6 : 1.25);
    const n = Math.ceil(long / 0.25);
    const points = [[0, 0]];
    for (let k = 0; k < n; k++) { // the turn grows and goes again; a little swing is laid over it
      const u = (k + 0.5) / n;
      const a = open * (u - Math.sin(u * TAU) / TAU) + (s.move === 'push' || s.move === 'still' ? 0 : 0.16 * Math.sin(u * TAU * 1.5 + r(3) * 6) * Math.sin(u * Math.PI));
      points.push([points[k][0] + (Math.cos(a) * long) / n, points[k][1] + (Math.sin(a) * long) / n]);
    }
    s.points = points;
    s.long = long;
    s.exit = open;
    s.sunAt = this.sunward(s, s.light?.from ?? 40);
    s.sunny = (s.light?.height ?? 35) < 50 && (s.light?.strong ?? 0.6) > 0.3;
    // the heart of the scene: inside its bend, or beside its middle
    const m = points[Math.floor(n * 0.55)];
    const a = Math.atan2(points[Math.min(n, Math.floor(n * 0.55) + 1)][1] - m[1], points[Math.min(n, Math.floor(n * 0.55) + 1)][0] - m[0]) + (s.side * Math.PI) / 2;
    const off = (s.heartRoom ?? 3) + 4.5;
    const deep = s.move === 'orbit' ? Math.max(off, long / Math.max(1.2, Math.abs(open))) : off;
    s.heart = s.move === 'push' || s.move === 'still' ? [points[n][0] + Math.cos(s.exit) * (off + 6), points[n][1] + Math.sin(s.exit) * (off + 6)] : [m[0] + Math.cos(a) * deep, m[1] + Math.sin(a) * deep];
    const xs = points.map((p) => p[0]);
    const zs = points.map((p) => p[1]);
    s.middle = [(Math.min(...xs) + Math.max(...xs)) / 2, (Math.min(...zs) + Math.max(...zs)) / 2];
    s.round = Math.max(...points.map((p) => Math.hypot(p[0] - s.middle[0], p[1] - s.middle[1]))) + 13; // how far its ground goes when it lies on a thing
  }

  /** What the next scene is to scene k: see Fit; and the thing of the link, where it stands. */
  fit(k) {
    const [a, b] = [this.scenes[k], this.scenes[k + 1]];
    const f = level(a.exit);
    const [x, z] = a.points.at(-1);
    const kind = a.link;
    const link = (a.leave = { kind, t: b.t });
    if (kind === 'into') { // a small opening before the camera; behind it the next scene
      const { hole } = a;
      const far = 1.4 + hole.d; // from where the way over the ground ends to the opening
      const at = [x + f[0] * far, hole.y, z + f[2] * far];
      const s = hole.w / DOOR;
      const half = hole.h / s / 2;
      link.fit = new Fit(s, f, UP, [at[0], at[1] - s * half, at[2]]);
      Object.assign(link, { at, into: f, w: hole.w, h: hole.h, shape: hole.shape, entry: half });
      a.stand = { x: at[0] + f[0] * hole.z - this.aside(f, hole.x)[0], z: at[2] + f[2] * hole.z - this.aside(f, hole.x)[1], yaw: -a.exit - Math.PI / 2 };
    } else if (kind === 'out') { // the opening is behind the camera; all this was inside a small thing of the next scene
      const { hole } = b.from;
      const s = DOOR / hole.w; // of this scene in one m of the next
      const half = (hole.h * s) / 2;
      const at = [x - f[0] * 1.6, half * 0.96, z - f[2] * 1.6];
      const bx = f.map((v) => -v); // the next scene goes on backwards
      link.fit = new Fit(s, bx, UP, [at[0], at[1] - s * hole.y, at[2]]);
      Object.assign(link, { at, into: f, w: DOOR, h: half * 2, shape: hole.shape });
      b.stand0 = { x: -hole.z, z: hole.x, yaw: Math.PI / 2 };
    } else if (kind === 'onto') { // the next scene lies on the upper side of a thing
      const { top } = a;
      const s = top.r / b.round;
      const at = [x + f[0] * (2.2 + top.r), top.y, z + f[2] * (2.2 + top.r)];
      const m = this.aside(f, 1);
      link.fit = new Fit(s, f, UP, [at[0] - s * (f[0] * b.middle[0] + m[0] * b.middle[1]), top.y, at[2] - s * (f[2] * b.middle[0] + m[1] * b.middle[1])]);
      link.at = at;
      a.stand = { x: at[0], z: at[2], yaw: -a.exit - Math.PI / 2 };
    } else if (kind === 'lift') { // this whole scene was lying on a thing of the next
      const { top } = b.from;
      const s = a.round / top.r;
      const bx = f.map((v) => -v);
      const m = this.aside(bx, 1);
      // the thing stands behind the beginning of the next way
      const c = [-2.3 - top.r * 0.4, 0];
      link.fit = new Fit(s, bx, UP, [a.middle[0] - s * (bx[0] * c[0] + m[0] * c[1]), -s * top.y, a.middle[1] - s * (bx[2] * c[0] + m[1] * c[1])]);
      b.stand0 = { x: c[0], z: c[1], yaw: Math.PI / 2 };
    } else if (kind === 'under') { // what looks like a mirror image is another place that stands on its head
      const at = [x + f[0] * 3.4, 0, z + f[2] * 3.4];
      link.fit = new Fit(1, f, [0, -1, 0], at);
      Object.assign(link, { at, r: 17, into: f });
    } else { // the wall before the camera is the ground of the next scene
      const at = [x + f[0] * (EYE + 3.2), 0, z + f[2] * (EYE + 3.2)];
      link.fit = new Fit(1, UP, f.map((v) => -v), at);
      link.at = at;
    }
  }

  /** So many metres to the right of a direction. */
  aside(f, m) {
    return [-f[2] * m, f[0] * m];
  }

  /** The camera's place at every moment of a scene, still with corners: along its line, and through its links. */
  travel(s) {
    const from = s.t;
    const n = (s.n = Math.max(2, Math.round((s.end - from) * RATE) + 1));
    const raw = (s.raw = new Float64Array(n * 3));
    const before = s.k ? this.scenes[s.k - 1].leave : null;
    const after = s.leave ?? null;
    const [y0, y1] = MOVES[s.move] ?? MOVES.glide;
    const dt = 1 / RATE;
    const f = level(s.exit);
    const end = s.points.at(-1);
    // how the way ends, backwards from the link: [x, y, z] by moments before it
    const tail = [];
    if (after?.kind === 'into') {
      const [scale, v] = [after.fit.s, this.speed(this.scenes[s.k + 1])];
      const most = 1.4 + s.hole.d;
      for (let d = 0; d < most; d += dt * Math.min(ZOOM * d + scale * v, s.v * 1.25)) tail.push([after.at[0] - f[0] * d, lerp(after.at[1], y1, smooth(d / most) ** 1.5), after.at[2] - f[2] * d]);
    } else if (after?.kind === 'onto') {
      const scale = after.fit.s;
      const [b, v] = [this.scenes[s.k + 1], this.speed(this.scenes[s.k + 1])];
      const [c, land] = [after.at, after.fit.point([0, MOVES[b.move]?.[0] ?? EYE, 0])];
      const most = Math.hypot(end[0] - land[0], end[1] - land[2]);
      for (let d = 0; d < most; d += dt * Math.min(ZOOM * d + scale * v, s.v * 1.2)) {
        const u = d / most;
        tail.push([lerp(land[0], end[0], u), land[1] + (Math.max(y1, c[1] + 0.9) - land[1]) * Math.min(1, u * 1.5) ** 1.15, lerp(land[2], end[1], u)]);
      }
    } else if (after?.kind === 'out') { // it stops, and draws back
      const back = 1.6;
      for (let d = 0; d < back; d += dt * lerp(1.5, 0.25, smooth(d / back))) tail.push([after.at[0] + f[0] * d, lerp(after.at[1], y1, smooth(d / back)), after.at[2] + f[2] * d]);
    } else if (after?.kind === 'lift') {
      let g = 0;
      const path = [];
      while (path.length < 2 * RATE) {
        path.push([end[0] - f[0] * g * 0.75, y1 + g * 0.66, end[1] - f[2] * g * 0.75]);
        g += dt * (ZOOM * g + 0.5) * smooth(path.length / RATE + 0.1);
      }
      tail.push(...path.reverse());
      s.lifted = g;
    } else if (after?.kind === 'under') {
      for (let d = 0; d < 3.4; d += dt * 1.6) tail.push([after.at[0] - f[0] * d, y1 * smooth(d / 3.4) ** 0.8, after.at[2] - f[2] * d]);
    } else if (after?.kind === 'tilt') { // the first half of the bend from the ground to the wall
      const r = 3.2;
      for (let a = Math.PI / 4; a < Math.PI / 2; a += (dt * s.v * 0.9) / r) tail.push([after.at[0] - f[0] * (EYE + r - Math.cos(a) * r), y1 + r - Math.sin(a) * r, after.at[2] - f[2] * (EYE + r - Math.cos(a) * r)]);
    }
    // and how it begins
    const head = [];
    let start = 0; // m along the line that the beginning has used up
    let y = y0;
    if (before?.kind === 'into') y = before.entry;
    else if (before?.kind === 'out') {
      const { hole } = s.from;
      const v = 1.5 / before.fit.s;
      let g = 0;
      while (g < 2.6) {
        head.push([g, lerp(hole.y, y0, smooth(g / 2.6)), 0]);
        g += dt * Math.min(ZOOM * g + v, s.v * 1.15);
      }
      start = 2.6;
    } else if (before?.kind === 'lift') {
      const [a, m] = [this.scenes[s.k - 1], before.fit];
      const p = m.back([a.raw[a.raw.length - 3], a.raw[a.raw.length - 2], a.raw[a.raw.length - 1]]);
      const to = [0.6, y0, 0];
      const all = Math.hypot(to[0] - p[0], to[1] - p[1], to[2] - p[2]);
      let g = 0;
      const v = (a.lifted * ZOOM + 0.5) / m.s;
      while (g < all) {
        head.push([0, 1, 2].map((c) => lerp(p[c], to[c], g / all)));
        g += dt * Math.min(ZOOM * (g + v), s.v * 1.15);
      }
      start = 0.6;
    } else if (before?.kind === 'under') {
      for (let d = 0; d < 3.4; d += dt * 1.6) head.push([d, y0 * smooth(d / 3.4) ** 0.8, 0]);
      start = head.at(-1)[0];
    } else if (before?.kind === 'tilt') {
      const r = 3.2;
      const a = this.scenes[s.k - 1];
      const low = MOVES[a.move]?.[1] ?? EYE;
      for (let q = Math.PI / 4; q > 0; q -= (dt * s.v * 0.9) / r) head.push([low + r - Math.sin(q) * r, EYE + r - Math.cos(q) * r, 0]);
      start = low + r;
      y = EYE;
    }
    if (tail.length + head.length > n - 8) { // a short scene: its links share what there is
      const k = (n - 8) / (tail.length + head.length);
      const thin = (l, m) => Array.from({ length: Math.max(1, Math.floor(l.length * k)) }, (_, i, q = Math.floor(l.length * k)) => l[m(i, q, l.length)]);
      if (tail.length) tail.splice(0, tail.length, ...thin(tail, (i, q, a) => Math.min(a - 1, Math.floor((i * a) / q))));
      if (head.length) head.splice(0, head.length, ...thin(head, (i, q, a) => Math.min(a - 1, Math.floor((i * a) / q))));
    }
    head.forEach((p, i) => raw.set(p, i * 3));
    tail.forEach((p, i) => raw.set(p, (n - 1 - i) * 3));
    // between them the line on the ground, slower where a phrase arrives and quicker in between
    const [i0, i1] = [head.length, n - tail.length];
    const downs = (this.beats?.downbeats ?? []).map((k) => this.beats.beats[k]).filter((_, k) => k % 2 === 0);
    const v = new Float64Array(i1 - i0);
    let d = 0;
    let all = 0;
    for (let i = i0; i < i1; i++) {
      const t = from + i * dt;
      while (d < downs.length - 1 && downs[d + 1] <= t) d++;
      const long = (downs[d + 1] ?? downs[d] + 4) - downs[d];
      const u = downs.length > 2 && t >= downs[d] && long < 7 ? (t - downs[d]) / long : 0.25;
      v[i - i0] = 1 - (0.12 + 0.3 * s.energy) * Math.cos(u * TAU);
      all += v[i - i0];
    }
    const way = s.long - start;
    let done = 0;
    const lead = before?.kind === 'into' || before?.kind === 'tilt' ? y : y0;
    for (let i = i0; i < i1; i++) {
      const u = done / (all || 1);
      const at = clamp((start + way * u) / s.long, 0, 1) * (s.points.length - 1);
      const k = Math.min(s.points.length - 2, Math.floor(at));
      const [p, q] = [s.points[k], s.points[k + 1]];
      const settle = Math.exp(-(i - i0) / RATE / 1.1);
      raw.set([lerp(p[0], q[0], at - k), lerp(lerp(y0, y1, smooth(u)), lead, settle), lerp(p[1], q[1], at - k)], i * 3);
      done += v[i - i0];
    }
  }

  /** A table of a scene with its neighbours' ends in its own measure. `key` holds numbers a, b, c [, size]; directions have no shift. */
  reach(s, key, w, direction = false) {
    const pad = Math.round(PAD * RATE);
    const n = s.n + 2 * pad;
    const out = new Float64Array(n * w);
    const [prev, next] = [this.scenes[s.k - 1], this.scenes[s.k + 1]];
    const put = (i, from, j, fit, back) => {
      const p = [0, 1, 2].map((c) => from[key][clamp(j, 0, from.n - 1) * w + c]);
      const q = direction ? (back ? fit.unturn(p) : fit.turn(p)) : back ? fit.back(p) : fit.point(p);
      for (let c = 0; c < 3; c++) out[i * w + c] = q[c];
      for (let c = 3; c < w; c++) out[i * w + c] = from[key][clamp(j, 0, from.n - 1) * w + c] * (back ? 1 / fit.s : fit.s); // lengths
    };
    for (let i = 0; i < n; i++) {
      const j = i - pad;
      if (j < 0 && prev) put(i, prev, Math.round((s.t - prev.t) * RATE) + j, prev.leave.fit, true);
      else if (j >= s.n - 1 && next) put(i, next, j - Math.round((next.t - s.t) * RATE), s.leave.fit, false);
      else for (let c = 0; c < w; c++) out[i * w + c] = s[key][clamp(j, 0, s.n - 1) * w + c];
    }
    return out;
  }

  place(s) {
    s.pad = Math.round(PAD * RATE);
    s.at = eased(this.reach(s, 'raw', 3), 3, 0.4);
  }

  // ---------------------------------------------------------------- asking for a moment

  scene(t) {
    let k = this.scenes.length - 1;
    while (k > 0 && this.scenes[k].t > t) k--;
    return this.scenes[k];
  }

  /** Numbers of a scene's table at a moment, as a curve through its neighbours. */
  read(s, key, t, out = [0, 0, 0], w = 3) {
    const table = s[key];
    const most = table.length / w;
    const x = clamp((t - s.t) * RATE + s.pad, 0, most - 1.001);
    const i = Math.floor(x);
    const u = x - i;
    for (let c = 0; c < w; c++) {
      const [p0, p1, p2, p3] = [table[Math.max(0, i - 1) * w + c], table[i * w + c], table[(i + 1) * w + c], table[Math.min(most - 1, i + 2) * w + c]];
      out[c] = p1 + 0.5 * u * (p2 - p0 + u * (2 * p0 - 5 * p1 + 4 * p2 - p3 + u * (3 * (p1 - p2) + p3 - p0)));
    }
    return out;
  }

  /** The camera in the measure of a scene: {eye, look, up}. */
  at(t, s = this.scene(t), out = { eye: [0, 0, 0], look: [1, 0, 0], up: [0, 1, 0] }) {
    this.read(s, 'at', t, out.eye);
    this.read(s, 'looks', t, out.look);
    this.read(s, 'ups', t, out.up);
    out.look = unit(out.look);
    const d = out.look[0] * out.up[0] + out.look[1] * out.up[1] + out.look[2] * out.up[2];
    out.up = unit(out.up.map((v, c) => v - d * out.look[c]));
    return out;
  }

  /** The same camera in the measure of the scene after `s`, or of the one before it. */
  through(cam, s, next) {
    const fit = next ? s.leave.fit : this.scenes[s.k - 1].leave.fit;
    return next ? { eye: fit.back(cam.eye), look: fit.unturn(cam.look), up: fit.unturn(cam.up) } : { eye: fit.point(cam.eye), look: fit.turn(cam.look), up: fit.turn(cam.up) };
  }

  /** Out of a thing and up from it the camera goes backwards, and sees what all of that was. It turns round when nobody sings for a moment. */
  turns(s) {
    s.backTill = -Infinity;
    if (!/out|lift/.test(this.scenes[s.k - 1]?.leave.kind)) return;
    const least = s.t + 1.8;
    const [first] = s.lines;
    if (!first || first.t > s.t + 4) return void (s.backTill = least);
    let best = null;
    s.lines.forEach((l, i) => {
      const read = Math.max(least, (l.chars?.at(-1) ?? l.end) + 0.3);
      const gap = Math.min(3, (s.lines[i + 1]?.t ?? s.end - 3) - read);
      const worth = gap - 0.06 * (read - s.t);
      if (!best || worth > best.worth) best = { worth, read };
    });
    s.backTill = best.read;
  }

  /** The direction in which the camera looks when nothing else draws it: where the way goes on, or, going backwards, where it came from. */
  ahead(s, t, span = 0.9) {
    return this.course(s, t, span) + (t < s.backTill ? Math.PI : 0);
  }

  course(s, t, span) {
    const [a, b] = [this.read(s, 'at', t - span * 0.3), this.read(s, 'at', t + span)];
    const l = Math.hypot(b[0] - a[0], b[2] - a[2]);
    return l > 0.05 || span > 6 ? Math.atan2(b[2] - a[2], b[0] - a[0]) : this.course(s, t, span * 2);
  }

  /** The great thing of a scene gets its place before anything else: where the camera has it before it for most of the time, near enough to be great, and
   *  never in the way. */
  great(s) {
    const set = s.set?.find((q) => q.how === 'one');
    const form = set && s.own.forms[set.form];
    if (!form) return void (s.heartRoom = 0);
    const { tx, ty } = this.lens;
    const eyes = [];
    for (let i = s.pad; i < s.n + s.pad; i += 12) eyes.push([s.at[i * 3], s.at[i * 3 + 1], s.at[i * 3 + 2], this.ahead(s, s.t + (i - s.pad) / RATE)]);
    const way = [];
    for (let i = 0; i < s.n + 2 * s.pad; i += 5) way.push([s.at[i * 3], s.at[i * 3 + 1], s.at[i * 3 + 2]]);
    let best = null;
    for (const size of [1, 0.8, 0.6, 0.45]) {
      const r = form.r * set.size * size;
      const high = form.high * set.size * size;
      const wants = clamp(Math.max(high * 0.9, r * 1.3), 6, 30); // from so far away it fills the picture well
      for (const u of [0.35, 0.55, 0.75, 0.95, 1.12, 1.3]) for (const off of s.move === 'orbit' ? [0] : [-1, -0.6, -0.3, 0, 0.3, 0.6, 1]) {
        const k = Math.min(s.points.length - 2, Math.floor(u * (s.points.length - 1)));
        const [p, q] = [s.points[k], s.points[k + 1]];
        const h = Math.atan2(q[1] - p[1], q[0] - p[0]);
        const more = Math.max(0, u - 1) * s.long + (u > 1 ? r : 0);
        const aside = off * (r + 3.5);
        const [x, z] = s.move === 'orbit' && u === 0.35 ? s.heart : [p[0] + Math.cos(h) * more - Math.sin(h) * aside, p[1] + Math.sin(h) * more + Math.cos(h) * aside];
        const face = eyes[Math.floor(eyes.length * 0.35)];
        const item = { name: set.form, parts: form.parts, x, y: 0, z, yaw: Math.PI / 2 - Math.atan2(face[2] - z, face[0] - x), size: set.size * size, moves: set.moves };
        const all = boxes(item, s.own.matters);
        if (this.stopped(s, x, z, r * 0.8)) continue;
        if (way.some((e) => Math.hypot(e[0] - x, e[2] - z) < r + 3 && all.some((b) => b.y - reachY(b) < e[1] + 0.6 && b.y + reachY(b) > e[1] - 1.2 && near(b, e[0], e[2]) < CLEAR))) continue;
        let score = 0;
        for (const [ex, ey, ez, a] of eyes) {
          const d = Math.hypot(x - ex, z - ez);
          const side = Math.abs(turned(Math.atan2(z - ez, x - ex) - a));
          if (side > Math.atan(tx) * 1.5 + Math.atan(r / d) * 0.5) continue;
          score += Math.min(1, high / d / ty, d / wants * 1.2) * (1 - 0.5 * smooth(side / Math.atan(tx))) / eyes.length;
        }
        score *= 0.55 + 0.45 * size;
        if (!best || score > best.score) best = { score, item, r, high, all };
      }
      if (best && best.score > 0.22) break;
    }
    if (!best) return void (s.heartRoom = 0);
    Object.assign(s, { hero: best.item, heroStones: best.all, heart: [best.item.x, best.item.z], heartRoom: best.r, heartHigh: best.high });
  }

  /** Where nothing may stand because a link needs the room. */
  stopped(s, x, z, r) {
    const before = this.scenes[s.k - 1]?.leave.kind;
    const { leave } = s;
    if (s.small && Math.hypot(x - s.middle[0], z - s.middle[1]) + r > s.round - 0.6) return true;
    if (before && /into|tilt/.test(before) && x - r < 0.5) return true; // the opening or the other ground is there
    if (before === 'under' && Math.hypot(x, z) < r + 7) return true;
    if (s.stand0 && Math.hypot(x - s.stand0.x, z - s.stand0.z) < r + s.from.room * 0.8 + 0.5) return true;
    if (!leave) return false;
    if (leave.kind === 'tilt' && (x - leave.at[0]) * Math.cos(s.exit) + (z - leave.at[2]) * Math.sin(s.exit) > -r) return true;
    if (leave.kind === 'under' && Math.hypot(x - leave.at[0], z - leave.at[2]) < r + 7) return true;
    return !!s.stand && Math.hypot(x - s.stand.x, z - s.stand.z) < r + s.thingRoom * 0.8 + 0.5;
  }

  // ---------------------------------------------------------------- the words

  /** Every line gets a place where the camera is going to look when it is sung. */
  words(s) {
    s.boards = [];
    const solid = []; // the great things that stand for certain
    const pillar = (x, z, r, h) => solid.push({ x, y: h / 2, z, ax: [1, 0, 0], ay: UP, az: [0, 0, 1], hx: r * 0.8, hy: h / 2, hz: r * 0.8 });
    if (s.hero) solid.push(...s.heroStones);
    if (s.stand) pillar(s.stand.x, s.stand.z, s.thingRoom, s.thingHigh);
    if (s.stand0) pillar(s.stand0.x, s.stand0.z, s.from.room, s.from.high);
    s.lines.forEach((l, i) => {
      const next = s.lines[i + 1]?.t ?? this.lines.find((o) => o.t > l.t)?.t ?? Infinity;
      const t1 = Math.max(l.t + 0.9, Math.min(next, (l.chars?.at(-1) ?? l.end) + 0.6));
      const b = this.scout(s, l, l.t, t1, s.boards.slice(-3), solid);
      b.stones = this.host(b).flatMap((it) => boxes(it, HOST));
      s.boards.push(b);
    });
    s.boards.forEach((b, i) => { // when it may be seen: from the end of the line before it, until another needs its place
      const prev = s.boards[i - 1];
      b.shown = Math.min(b.t0 - 0.3, Math.max(b.t0 - (b.scatter ? 3 : 1.6), prev ? prev.t1 - 0.15 : b.t0 - 3));
      b.till = Infinity;
    });
    s.boards.forEach((b, i) => {
      const o = s.boards.slice(i + 1).find((q) => Math.hypot(b.x - q.x, b.z - q.z) < (b.w + q.w) * 0.3 || crossed(b, q));
      if (o) b.till = Math.max(b.t1 + 0.4, o.shown - 0.4);
    });
  }

  /** What a line needs to stand on, as a form of the place: a wall, a pillar, a gate, a beam. */
  host(b) {
    const k = b.fit ?? 1;
    const [w, h] = [b.w * k, b.h * k];
    const foot = b.y0 + (b.h - h) / 2;
    const top = foot + h;
    const parts = { wall: [{ kind: 'block', w: w * 1.16, h: top + h * 0.16, d: 0.35, z: -0.21 }, { kind: 'block', w: w * 1.19, h: 0.3, d: 0.5, z: -0.21 }, { kind: 'block', w: w * 1.19, h: 0.16, d: 0.55, y: top + h * 0.16, z: -0.21 }], shadow: [{ kind: 'block', w: w * 1.3, h: top + h * 0.2 + 0.3, d: 0.35, z: -0.21 }], wrap: [{ kind: 'post', w: 2 / b.curve - 0.08, d: 2 / b.curve - 0.08, h: top + 2.5, z: -1 / b.curve }],
      door: [{ kind: 'arch', w: b.w * 1.18 + 0.6, h: top * 1.25 + 1, d: 0.7 }] }[b.on]
      ?? (b.y0 > 0.45 && b.on === 'stand' ? [{ kind: 'block', w: b.w * 1.02, h: b.y0 - 0.02, d: 0.5 }] : []);
    if (!parts.length) return [];
    return [{ name: 'host', parts: parts.map((p) => ({ x: 0, y: 0, z: 0, turn: 0, tilt: 0, matter: 'board', ...p })), x: b.x, y: 0, z: b.z, yaw: Math.PI / 2 - b.facing, size: 1, seed: b.n * 31 + 5, when: b.t0 }];
  }

  /** Tries places as somebody would who looks for the best angle, and takes the best. */
  scout(s, l, t0, t1, past, solid) {
    const { tx, ty } = this.lens;
    const tall = tx < ty;
    const at = (t) => this.read(s, 'at', t);
    const [A, M, B] = [at(t0 - 0.05), at((t0 + t1) / 2), at(t1)];
    const hM = this.ahead(s, (t0 + t1) / 2);
    const mode = l.on === 'road' && M[1] < 2.8 ? 'stand' : l.on; // on the ground it can only be read from above
    const seen = past.at(-1);
    const looked = seen ? Math.atan2(seen.z - A[2], seen.x - A[0]) : this.ahead(s, t0);
    const inward = Math.atan2(s.heart[1] - M[2], s.heart[0] - M[0]);
    const share = tall ? 0.94 : l.long > 22 ? 0.9 : 0.76;
    const before = this.scenes[s.k - 1]?.leave;
    const door = before?.kind === 'into' && t0 < s.t ? before : null; // it is read through the opening already
    const leaving = s.leave && s.end - t1 < 2.4 ? s.leave : null; // the last one stands where the way goes on
    const goal = leaving?.at ? Math.atan2(leaving.at[2] - M[2], leaving.at[0] - M[0]) : null;
    let best = null;
    for (const beta of door ? [0, 0.12, 0.25] : [0.1, 0.22, 0.36, 0.52, 0.72, 1]) for (const side of [-1, 1]) for (const near of [5.5, 7.5, 10, 13]) for (const twist of /wall|shadow/.test(mode) ? [0.2, 0.42, 0.6] : [0, 0.2, 0.38]) {
      const a = (goal ?? (s.move === 'orbit' ? hM + turned(inward - hM) * 0.5 : hM)) + side * beta;
      const [ux, uz] = [Math.cos(a), Math.sin(a)];
      const gone = (B[0] - M[0]) * ux + (B[2] - M[2]) * uz;
      const D = near + Math.max(0, gone); // so far away that it is `near` at the end
      const [x, z] = [M[0] + ux * D, M[2] + uz * D];
      const [dA, dB] = [Math.hypot(x - A[0], z - A[2]), Math.hypot(x - B[0], z - B[2])];
      const [aA, aB] = [Math.atan2(z - A[2], x - A[0]), Math.atan2(z - B[2], x - B[0])];
      const facing = Math.atan2(M[2] - z, M[0] - x) + side * twist; // the way its front looks
      const slant = (p) => Math.cos(turned(Math.atan2(p[2] - z, p[0] - x) - facing));
      const least = Math.min(slant(A), slant(B));
      if (least < 0.5 || dB < 3.6) continue;
      const close = Math.min(dA, dB);
      const [w, h] = block(l, (2 * tx * share * close) / Math.max(0.8, slant(M)), 2 * ty * close * (tall ? 0.44 : 0.5));
      let score = 2.4 * Math.min(1, dB / dA, dA / dB) + 0.8 * least - 0.6 * Math.abs(turned(aA - looked)) - 0.5 * Math.abs(turned(aB - aA)) - 0.3 * Math.abs(turned(aB - this.ahead(s, t1))) + 0.35 * chance(this.seed, l.n * 8 + side, near * 4 + beta * 50);
      const me = { x, z, w, h, facing, y0: 0.5, t0, t1, n: l.n, on: mode, curve: 1 / (w * 0.52) };
      if (door) score -= 3 * Math.max(0, (w * 0.5) / (dA) - DOOR * 0.46 / Math.max(0.5, -A[0]));
      for (const o of past) { // not behind the last one, nor through it
        if (crossed(me, o)) score -= 4;
        for (const p of [A, M, B]) {
          const [d, e] = [Math.hypot(x - p[0], z - p[2]), Math.hypot(o.x - p[0], o.z - p[2])];
          const apart = Math.abs(turned(Math.atan2(z - p[2], x - p[0]) - Math.atan2(o.z - p[2], o.x - p[0])));
          const free = apart - Math.atan(w / 2 / d) - Math.atan(o.w / 2 / Math.max(e, 1));
          if (free < 0 && e < d + 1 && apart < 1.4) score -= 1.1 * Math.min(1, -free * 2);
        }
      }
      if (this.passes(s, me, t0 - 8)) score -= mode === 'door' ? -0.4 : 2.4;
      if (Math.hypot(x - s.heart[0], z - s.heart[1]) < (s.heartRoom ?? 3) + w * 0.3) score -= 2;
      if (s.heartRoom) { // the great thing of the scene is in the picture, beside or behind the words
        const seenAt = (p) => Math.abs(turned(Math.atan2(s.heart[1] - p[2], s.heart[0] - p[0]) - Math.atan2(z - p[2], x - p[0])));
        const deep = Math.hypot(s.heart[0] - M[0], s.heart[1] - M[2]);
        const beside = (seenAt(M) * deep - s.heartRoom) / deep;
        const half = Math.atan(tx);
        score += 1.7 * (1 - smooth((beside - half * 0.35) / (half * 0.7))) * (deep > D - 1 || seenAt(M) * D > w * 0.5 ? 1 : -0.6);
      }
      if (s.sunny) score -= 1.6 * smooth(1 - Math.abs(turned(Math.atan2(z - M[2], x - M[0]) - s.sunAt)) / 0.75); // light letters drown in the sun
      if (/wall|shadow|wrap/.test(mode)) score += 1.6 * Math.min(0.45, Math.cos(turned(facing - s.sunAt))) + (mode === 'wall' && s.heartRoom && Math.hypot(s.heart[0] - M[0], s.heart[1] - M[2]) > D && Math.abs(turned(inward - a)) < 0.5 ? -1.2 : 0);
      if (score < (best?.score ?? -99)) continue;
      const eyes = [A, M, B];
      for (const e of eyes) for (const p of aims(me)) if (solid.some((q) => blocks(q, e, p))) score -= 0.3; // or behind a great thing
      for (const o of past) if (o.stones.length) for (const e of eyes) for (const p of aims(me)) if (o.stones.some((q) => blocks(q, e, p))) score -= 0.25; // behind the wall of another
      const stones = mode === 'stand' ? [] : this.host(me).flatMap((it) => boxes(it, HOST));
      if (stones.length) for (const o of past) for (const u of [0, 0.5, 1]) { // nor before it
        const e = at(lerp(o.t0, o.t1, u));
        for (const p of aims(o)) if (stones.some((q) => blocks(q, e, p))) score -= 0.35;
      }
      if (leaving?.at && leaving.kind !== 'out') { // and not before the thing of the link
        const p = [leaving.at[0], Math.max(0.5, leaving.at[1]), leaving.at[2]];
        for (const u of [0.2, 0.9]) if (blocks(plate(me), at(lerp(t1, s.end, u)), p)) score -= 2;
      }
      if (!best || score > best.score) best = { score, x, z, w, h, facing, side, d: close };
    }
    best ??= { score: -9, x: M[0] + Math.cos(hM) * 10, z: M[2] + Math.sin(hM) * 10, w: 18 * tx * share, h: 7 * ty, facing: hM + Math.PI, side: 1, d: 9 };
    const eye = (A[1] + B[1]) / 2;
    if (mode === 'road') best.h = Math.min(best.h, eye * 0.78);
    const y0 = mode === 'hang' ? Math.max(1.1, eye - best.h * 0.1) : mode === 'float' ? 0.22 : /wall|shadow/.test(mode) ? Math.max(0.6, eye - best.h * 0.42) : mode === 'road' ? 0.1 : Math.max(0.1, eye - best.h * 0.6);
    const b = { n: l.n, t0, t1, read: Math.min(t1, (l.chars?.at(-1) ?? l.end - 0.3) + 0.15), on: mode, ...best, y0, curve: mode === 'wrap' ? 1 / (best.w * 0.52) : 0 };
    if (mode === 'scatter') b.scatter = { eye: at(t0 + 0.12), deep: 0.55 }; // seen from here, and from nowhere else, the letters are the line
    if (mode === 'shadow') { // a lamp stands to the side of the camera's way; before it hangs a tangle that throws the line on the wall
      const [nx, nz] = [Math.cos(best.facing), Math.sin(best.facing)];
      b.scatter = { eye: [best.x + nx * best.w * 0.75 - nz * best.side * best.w * 0.5, y0 + best.h * 1.15, best.z + nz * best.w * 0.75 + nx * best.side * best.w * 0.5], deep: 0.35 };
    }
    if (mode === 'road') b.scatter = { eye: at(lerp(t0, t1, 0.35)), deep: 0 };
    return b;
  }

  /** Whether the way leads through a board, from a moment on. */
  passes(s, b, from) {
    const [ux, uz] = [-Math.sin(b.facing), Math.cos(b.facing)];
    const [nx, nz] = [Math.cos(b.facing), Math.sin(b.facing)];
    let last = null;
    for (let i = Math.max(0, Math.round((from - s.t) * RATE)) + s.pad; i < s.n + s.pad; i += 6) {
      const [dx, dz] = [s.at[i * 3] - b.x, s.at[i * 3 + 2] - b.z];
      const side = dx * nx + dz * nz;
      if (Math.abs(dx * ux + dz * uz) < b.w / 2 + 0.7 && (Math.abs(side) < 0.7 || (last !== null && last * side < 0))) return true;
      last = side;
    }
    return false;
  }

  // ---------------------------------------------------------------- the look

  /** Where the camera looks and what is up for it, moment by moment, still with corners. */
  gaze(s) {
    const { boards } = s;
    const looks = (s.see = new Float64Array(s.n * 3));
    const ups = (s.top3 = new Float64Array(s.n * 3));
    const before = this.scenes[s.k - 1]?.leave;
    const after = s.leave;
    const f = level(s.exit);
    let was = s.k ? before.fit.unturn(this.scenes[s.k - 1].see.slice(-3)) : null; // where the camera was looking a moment ago
    let b = -1;
    const all = [...boards, ...(this.scenes[s.k + 1]?.boards ?? []).filter((o) => o.t0 < s.end).map((o) => ({ ...o, far: true }))];
    for (let i = 0; i < s.n; i++) {
      const t = s.t + i / RATE;
      while (b < all.length - 1 && Math.min(all[b + 1].t0 - 0.1, Math.max(all[b + 1].t0 - 0.45, all[b]?.read ?? 0)) <= t) b++;
      const e = [0, 1, 2].map((c) => s.at[(i + s.pad) * 3 + c]);
      const q = this.read(s, 'at', t + 2.4);
      let look = [q[0] - e[0], (q[1] - e[1]) * 0.35, q[2] - e[2]];
      look = Math.hypot(look[0], look[2]) < 0.25 || t < s.backTill ? level(this.ahead(s, t)) : unit(look);
      let up = UP;
      const mix = (to, k) => (look = unit(look.map((v, c) => lerp(v, to[c], k))));
      const next = all.find((x) => x.t0 > t)?.t0 ?? Infinity;
      const last = all.findLast((x) => x.t1 <= t)?.t1 ?? -Infinity;
      if (s.heartRoom && (t > last + 0.4 || !all.length) && t < next - 0.8) { // nobody sings: the great thing of the scene draws the look
        const m = [s.heart[0] - e[0], (s.heartHigh ?? 2.4) * 0.55 - e[1], s.heart[1] - e[2]];
        const d = Math.hypot(...m) || 1;
        mix(m.map((v) => v / d), 0.85 * smooth((60 - d) / 30));
      }
      const o = all[b];
      if (o && !o.far && t < o.t1 + 0.2) {
        const slide = (clamp((t - o.t0) / (o.t1 - o.t0), 0, 1) - 0.5) * 0.14 * o.w; // a little along with the voice
        look = unit([o.x + Math.sin(o.facing) * slide - e[0], (o.on === 'road' ? 0.2 * o.h : o.y0 + o.h * 0.5) - e[1], o.z - Math.cos(o.facing) * slide - e[2]]);
      } else if (after && t > s.end - (after.kind === 'into' ? 2.8 : 2.4)) {
        if (after.kind === 'into' || after.kind === 'onto') {
          const p = after.kind === 'into' ? after.at.map((v, c) => v + after.into[c] * after.w * 2) : after.fit.point([5, 0.9, 0]);
          look = unit(p.map((v, c) => v - e[c]));
        } else if (after.kind === 'out') look = f;
        else if (after.kind === 'lift') look = unit([s.middle[0] - e[0], 0.4 - e[1], s.middle[1] - e[2]].map((v, c) => v + f[c] * 11));
      }
      if (after?.kind === 'under') { // it turns over on its way through the surface
        const a = smooth((t - s.end + 2.1) / 4.2) * Math.PI;
        const r = [-f[2], 0, f[0]];
        if (a > 0) [look, up] = [unit(look.map((v, c) => lerp(v, f[c] - UP[c] * 0.12, smooth((t - s.end + 2.8) / 2)))), UP.map((v, c) => v * Math.cos(a) + r[c] * Math.sin(a))];
      } else if (after?.kind === 'tilt') {
        const a = (smooth((t - s.end + 2.7) / 3) * Math.PI) / 2; // it looks where the next way leads before it is there
        if (a > 0) [look, up] = [f.map((v, c) => v * Math.cos(a) + UP[c] * Math.sin(a)), f.map((v, c) => -v * Math.sin(a) + UP[c] * Math.cos(a))];
      }
      if (before?.kind === 'under') {
        const a = (1 - smooth((t - s.t + 2.1) / 4.2)) * Math.PI;
        if (a > 1e-6) [look, up] = [unit(look.map((v, c) => lerp(v, level(0)[c] + UP[c] * 0.12, 1 - smooth((t - s.t - 0.3) / 1.6)))), [0, Math.cos(a), -Math.sin(a)]];
      } else if (before?.kind === 'tilt') {
        const a = ((1 - smooth((t - s.t + 2.7) / 3)) * Math.PI) / 2;
        const x = level(0);
        if (a > 1e-6) [look, up] = [x.map((v, c) => v * Math.cos(a) - UP[c] * Math.sin(a)), x.map((v, c) => v * Math.sin(a) + UP[c] * Math.cos(a))];
      } else if (t < Math.min(s.backTill, (boards[0]?.t0 ?? Infinity) - 0.4, s.t + 5)) { // at what all of that was
        const back = before.kind === 'out' ? [-e[0], s.from.hole.y - e[1], -e[2]] : [s.stand0.x - e[0], s.from.top.y - e[1], s.stand0.z - e[2]];
        look = unit(back.map((v, c) => v + (c ? 0 : -0.4)));
      }
      if (was) look = toward(was, look, (QUICK / RATE) * Math.PI / 180);
      was = look;
      looks.set(look, i * 3);
      ups.set(up, i * 3);
    }
  }

  look(s) {
    s.looks = eased(this.reach(s, 'see', 3, true), 3, 0.4);
    s.ups = eased(this.reach(s, 'top3', 3, true), 3, 0.4);
  }

  /** A line that has been sung leaves when it would stand over or behind one that is read. */
  tidy(s) {
    const area = (cam, o) => {
      const c = [[-0.5, 0], [0.5, 0], [-0.5, 1], [0.5, 1]].map(([i, j]) => this.seen(cam, [o.x - Math.sin(o.facing) * o.w * i, o.y0 + o.h * j, o.z + Math.cos(o.facing) * o.w * i]));
      if (c.every((p) => p[2] < 0.3)) return null;
      const [x, y] = [c.map((p) => p[0] / Math.max(0.3, p[2])), c.map((p) => p[1] / Math.max(0.3, p[2]))];
      return [Math.min(...x), Math.min(...y), Math.max(...x), Math.max(...y)];
    };
    s.boards.forEach((b, i) => {
      for (const o of s.boards.slice(i + 1, i + 5)) {
        if (b.till < o.shown) break;
        const over = [0, 0.35, 0.7, 1].some((u) => {
          const cam = this.at(lerp(o.t0 - 0.2, o.t1, u), s);
          const [p, q] = [area(cam, b), area(cam, o)];
          return p && q && Math.min(p[2], q[2]) - Math.max(p[0], q[0]) > 0 && Math.min(p[3], q[3]) - Math.max(p[1], q[1]) > 0;
        });
        if (over) b.till = Math.min(b.till, Math.max(b.t1 + 0.35, o.t0));
      }
    });
  }

  /** How much smaller a board has to be to be seen whole while it is sung. */
  fits(s, o) {
    const { tx, ty } = this.lens;
    let most = 0;
    for (const t of [0.12, 0.4, 0.7, 1].map((u) => lerp(o.t0, o.read, u))) {
      const cam = this.at(t, s);
      for (const [i, j] of [[-0.5, 0], [0.5, 0], [-0.5, 1], [0.5, 1]]) {
        const p = this.seen(cam, [o.x - Math.sin(o.facing) * o.w * i, o.y0 + o.h * j, o.z + Math.cos(o.facing) * o.w * i]);
        most = Math.max(most, p[2] < 0.5 ? 9 : Math.abs(p[0] / p[2]) / tx / 0.95, p[2] < 0.5 ? 9 : Math.abs(p[1] / p[2]) / ty / 0.95);
      }
    }
    return clamp(1 / most, 0.55, 1);
  }

  /** A point as the camera sees it: to the right, up, and how far away. */
  seen({ eye, look, up }, p) {
    const d = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
    const r = cross3(look, up);
    return [d[0] * r[0] + d[1] * r[1] + d[2] * r[2], d[0] * up[0] + d[1] * up[1] + d[2] * up[2], d[0] * look[0] + d[1] * look[1] + d[2] * look[2]];
  }

  // ---------------------------------------------------------------- Velody

  /** Where she wants to be: beside or on the words while they are sung, ahead on the way while nobody sings, first through every link. */
  lead(s) {
    const R = 0.8;
    const { tx, ty } = this.lens;
    const spots = [];
    const put = (t, x, y, z, r = R) => spots.push({ t, x, y, z, r });
    const forward = (t) => {
      const c = this.at(t + 0.6, s);
      const l = Math.hypot(c.look[0], c.look[2]) || 1;
      const side = chance(this.seed, Math.round(t * 3)) < 0.5 ? -1 : 1;
      return [c.eye[0] + (c.look[0] / l) * 6 - (c.look[2] / l) * 6 * tx * 0.32 * side, 0, c.eye[2] + (c.look[2] / l) * 6 + (c.look[0] / l) * 6 * tx * 0.32 * side];
    };
    const before = this.scenes[s.k - 1]?.leave;
    if (before && /into|under|tilt|onto/.test(before.kind)) put(s.t - 9, 6.5, 0, -1.6 * s.side);
    else put(s.t - 9, ...forward(s.t + 1));
    s.boards.forEach((o, i) => {
      const next = s.boards[i + 1];
      const [w, h] = [o.w * o.fit, o.h * o.fit];
      let best = null;
      const [nx, nz] = [Math.cos(o.facing), Math.sin(o.facing)];
      const tries = [];
      for (const side of [-1, 1]) for (const front of [0.6, 2, 3.6, 5]) for (const off of [0.36, 0.5, 0.66, 0.82]) tries.push([side * (off * w + R), 0, front]);
      if (/stand|wall|float/.test(o.on)) for (const side of [-0.3, 0, 0.32]) tries.push([side * w, o.y0 + h * 0.98, 0.15]);
      for (const front of [2.6, 4]) for (const side of [-0.34, 0, 0.34]) tries.push([side * w, 0, front]);
      const frames = [0.15, 0.6, 1].map((u) => this.at(lerp(o.t0, o.t1, u), s));
      for (const [side, y, front] of tries) {
        const p = [o.x - nz * side + nx * front, y, o.z + nx * side + nz * front];
        let score = 0.25 * chance(this.seed, o.n, Math.round(side * 9 + front * 5)) + (y > 0 ? 0.25 : 0);
        for (const cam of frames) {
          const q = this.seen(cam, [p[0], p[1] + R, p[2]]);
          if (q[2] < 2.2) { score -= 3; continue; }
          const [mx, my, mr] = [q[0] / q[2], q[1] / q[2], (R * 1.4) / q[2]]; // with her hat and what she does
          score -= 2.4 * Math.max(0, (Math.abs(mx) + mr) / tx - 0.97) + 2.4 * Math.max(0, (Math.abs(my) + mr) / ty - 0.95);
          score += 1.5 * Math.min(mr / Math.min(tx, ty), 0.34);
          const c = [[-0.5, 0], [0.5, 0], [-0.5, 1], [0.5, 1]].map(([a, b]) => this.seen(cam, [o.x - nz * w * a, o.y0 + h * b, o.z + nx * w * a])); // not on the words
          const [x0, x1, y0, y1] = [Math.min(...c.map((v) => v[0] / v[2])), Math.max(...c.map((v) => v[0] / v[2])), Math.min(...c.map((v) => v[1] / v[2])), Math.max(...c.map((v) => v[1] / v[2]))];
          const [ox, oy] = [Math.min(mx + mr, x1) - Math.max(mx - mr, x0), Math.min(my + mr, y1) - Math.max(my - mr, y0)];
          if (ox > 0 && oy > 0) score -= 1.8 * Math.min(1, (Math.min(ox, oy) / mr) * 0.8);
        }
        if (!best || score > best.score) best = { score, p };
      }
      put(o.t0 - 0.35, ...best.p);
      if ((next?.t0 ?? s.end) - o.t1 > 2.4) for (let t = o.t1 + 0.5; t < (next?.t0 ?? s.end) - 1.6; t += 1.3) put(t, ...forward(t));
    });
    if (!s.boards.length) for (let t = s.t + 1.5; t < s.end - 2; t += 1.3) put(t, ...forward(t));
    const after = s.leave;
    if (after) { // she is the first through it
      const f = level(s.exit);
      const k = after.fit.s;
      if (after.kind === 'into') put(s.end - 1.7, ...after.fit.point([5.5, 0, -1.4]), R * k);
      else if (after.kind === 'under') put(s.end - 1.3, ...after.fit.point([6.5, 0, -1.8]));
      else if (after.kind === 'tilt') put(s.end - 1.4, ...after.fit.point([7.5, 0, -1.4 * this.scenes[s.k + 1].side]));
      else if (after.kind === 'onto') put(s.end - 1.6, ...after.fit.point([6.5, 0, -1.6 * this.scenes[s.k + 1].side]), R * k);
      else if (after.kind === 'out') put(s.end - 2.2, after.at[0] + f[0] * 5.5 - f[2] * 1.3, 0, after.at[2] + f[2] * 5.5 + f[0] * 1.3);
      else put(s.end - 2.2, s.middle[0], 0, s.middle[1]);
    }
    s.spots = spots;
    s.hers = new Float64Array(s.n * 5);
    let j = 0;
    for (let i = 0; i < s.n; i++) {
      while (j < spots.length - 1 && spots[j + 1].t <= s.t + i / RATE) j++;
      s.hers.set([spots[j].x, spots[j].y, spots[j].z, spots[j].r, 0], i * 5);
    }
    for (let q = 1; q < spots.length; q++) { // from one place to another she leaps
      const far = Math.hypot(spots[q].x - spots[q - 1].x, spots[q].z - spots[q - 1].z);
      if (far < 1.5 || spots[q].r !== R) continue;
      const [a, n] = [Math.round((spots[q].t - s.t - 0.5) * RATE), RATE];
      for (let i = Math.max(0, a); i < Math.min(s.n, a + n); i++) s.hers[i * 5 + 4] = Math.max(s.hers[i * 5 + 4], Math.sin(((i - a) / n) * Math.PI) ** 2 * Math.min(1.5, far * 0.16));
    }
  }

  her(s) {
    s.she = eased(this.reach(s, 'hers', 5), 5, 0.32);
  }

  // ---------------------------------------------------------------- the things of a scene

  /** How high the ground is: flat where the way goes and where words stand, hills further out. */
  ground(s, x, z, relief) {
    if (!relief || s.small) return 0;
    const d = this.away(s, x, z);
    return smooth((d - 8) / 20) * relief * (hills(x + s.k * 91, z) * 3 + 2 + 0.05 * Math.min(60, d));
  }

  /** How far from the way a point is. */
  away(s, x, z) {
    let least = Infinity;
    for (let k = 0; k < s.points.length; k += 6) least = Math.min(least, (s.points[k][0] - x) ** 2 + (s.points[k][1] - z) ** 2);
    return Math.sqrt(least);
  }

  /** The direction of the sun when it shall stand so many degrees to the right of the camera's first look. */
  sunward(s, degrees) {
    return s.exit * 0.4 + (degrees * Math.PI) / 180;
  }

  /** Puts the forms of a description where they belong: [{name, parts, x, y, z, yaw, size, seed, when}]. Whatever would stand in the way, or in the look
   *  at a line that is sung or at a link, stands elsewhere or not at all. */
  things(s, plan) {
    const out = [];
    const { at, pad } = s;
    const taken = [];
    const n = s.n + pad; // with what the last scene sees of it
    const from = Math.max(0, pad - (s.k && /into|tilt|under/.test(this.scenes[s.k - 1].leave.kind) ? pad * 0.8 : 0));
    const sights = s.boards.map((b) => ({ eyes: [0.02, 0.3, 0.55, 0.8, 1].map((u) => this.read(s, 'at', lerp(b.t0, b.t1, u))), aims: aims(b, 9, 4), x: b.x, z: b.z, far: b.d * 2.4 }));
    if (s.leave?.at) for (const _ of [0]) sights.push({ eyes: [2.6, 1.8, 1, 0.4].map((u) => this.read(s, 'at', s.end - u)), aims: [[s.leave.at[0], Math.max(0.3, s.leave.at[1]), s.leave.at[2]]], x: s.leave.at[0], z: s.leave.at[2], far: 14 });
    if (s.stand0) sights.push({ eyes: [0.4, 1.2, 2, 2.8].map((u) => this.read(s, 'at', s.t + u)), aims: [[s.stand0.x, (s.from.hole ?? s.from.top).y, s.stand0.z]], x: s.stand0.x, z: s.stand0.z, far: 12 });
    const hosts = s.boards.flatMap((b) => b.stones);
    const free = (item, r, { gap = 0.4, crowd = true, over = false } = {}) => {
      if (this.stopped(s, item.x, item.z, r)) return false;
      if (crowd && taken.some((o) => Math.hypot(o.x - item.x, o.z - item.z) < o.r + r * 0.8 + gap)) return false;
      const all = boxes(item, plan.matters);
      for (const b of all) [b.hx, b.hy, b.hz] = [b.hx + 0.12, b.hy + 0.12, b.hz + 0.12];
      const low = Math.min(...all.map((b) => b.y - reachY(b)));
      for (let i = from; i < n; i += 5) {
        const [dx, dy, dz] = [at[i * 3] - item.x, at[i * 3 + 1], at[i * 3 + 2] - item.z];
        if (Math.abs(dx) > r + 3 || Math.abs(dz) > r + 3 || (over && low > dy + 0.7)) continue;
        for (const b of all) if (b.y - reachY(b) < dy + 0.6 && b.y + reachY(b) > dy - 1.2 && near(b, at[i * 3], at[i * 3 + 2]) < CLEAR) return false;
      }
      for (const q of all) if (hosts.some((h) => near(q, h.x, h.z) < 0.3 && q.y - reachY(q) < h.y + reachY(h))) return false;
      for (const { eyes, aims: list, x, z, far } of sights) {
        if (Math.hypot(x - item.x, z - item.z) > far + r + 8) continue;
        for (const q of all) for (const e of eyes) for (const p of list) if (blocks(q, e, p)) return false;
      }
      return true;
    };
    const stand = (name, x, z, yaw, when, { size = 1, id = 0, moves = null, sure = false, ...how } = {}) => {
      const form = plan.forms[name];
      if (!form) return false;
      const item = { name, parts: form.parts, x, z, yaw, size, moves, seed: (this.seed ^ Math.imul(id + s.k * 1000 + 1, 2654435761)) >>> 8, when, y: how.over ? 0 : this.ground(s, x, z, plan.ground.relief) - (plan.ground.relief ? 0.1 : 0) };
      const wide = form.r * size;
      if (!sure && !free(item, wide, how)) return false;
      if (how.crowd !== false) taken.push({ x, z, r: wide * 0.8 });
      out.push(item);
      return true;
    };
    let id = 0;
    if (s.stand && s.thing) stand(s.thing, s.stand.x, s.stand.z, s.stand.yaw, s.end, { sure: true, id: id++ });
    if (s.stand0 && s.from.thing) stand(s.from.thing, s.stand0.x, s.stand0.z, s.stand0.yaw, s.t, { sure: true, id: id++ });
    const time = (u) => lerp(s.t, s.end, u);
    const along = (m) => { // a point of the line, and the direction there
      const k = clamp(Math.round(m / 0.25), 0, s.points.length - 2);
      const [p, q] = [s.points[k], s.points[k + 1]];
      return [p[0], p[1], Math.atan2(q[1] - p[1], q[0] - p[0])];
    };
    const sets = [...(s.set ?? [])].sort((a, b) => ORDER.indexOf(a.how) - ORDER.indexOf(b.how)); // the great things first
    for (const set of sets) {
      const form = plan.forms[set.form];
      if (!form) continue;
      const { size, how, moves } = set;
      const r = form.r * size;
      if (how === 'one') {
        if (s.hero && set.form === s.hero.name) stand(set.form, s.hero.x, s.hero.z, s.hero.yaw, time(0.5), { size: s.hero.size, id: id++, moves, sure: true });
        continue;
      }
      if (how === 'ring') {
        const R = clamp(set.off || r + 9, r + (s.heartRoom ?? 3) + 0.6, 40);
        const m = clamp(Math.round((TAU * R) / Math.max(r * 2.1, set.every || r * 3)), 3, 36);
        for (let k = 0; k < m; k++) {
          const a = (k / m) * TAU + chance(this.seed, 12, s.k);
          stand(set.form, s.heart[0] + Math.cos(a) * R, s.heart[1] + Math.sin(a) * R, -Math.PI / 2 - a, time(0.5), { size, id: id++, moves });
        }
        continue;
      }
      const every = Math.max(r * (how === 'over' ? 0.8 : 1.6), set.every || r * 3, 1);
      const base = set.off || r + 2.4;
      const step = how === 'scatter' ? every * 0.55 : every;
      for (let m = step * 0.4 - (how === 'far' ? 10 : 0); m < s.long + (how === 'far' ? 24 : 9); m += step) {
        const [px, pz, h] = along(m);
        const over = Math.max(0, m - s.long);
        const [x, z] = [px + Math.cos(h) * (over + Math.min(0, m)), pz + Math.sin(h) * (over + Math.min(0, m))];
        const [rx, rz] = [-Math.sin(h), Math.cos(h)];
        const yaw = -h - Math.PI / 2; // its front looks back along the way
        const when = time(clamp(m / s.long, 0, 1));
        if (how === 'over') stand(set.form, x, z, yaw, when, { size, id, over: true, crowd: false, moves });
        else if (how === 'scatter' || how === 'far') {
          const side = chance(this.seed, id + s.k * 99, 31) < 0.5 ? -1 : 1;
          const off = how === 'far' ? Math.max(24, set.off) + 26 * chance(this.seed, id, 32) : r + 2.2 + (base + 13) * chance(this.seed, id + s.k * 99, 32) ** 1.6;
          stand(set.form, x + rx * off * side, z + rz * off * side, how === 'far' ? yaw - (side * Math.PI) / 2 : chance(this.seed, id, 33) * TAU, when, { size: size * lerp(0.75, 1.3, chance(this.seed, id, 34)), id, moves });
        } else for (const side of how === 'left' ? [-1] : how === 'right' ? [1] : [-1, 1]) for (const more of [0, 1.2, 2.8, 5]) // further out where it would stand in a look
          if (stand(set.form, x + rx * (base + more) * side, z + rz * (base + more) * side, yaw - (side * Math.PI) / 2, when, { size, id: id * 3 + side + 1, gap: 0.05, moves })) break;
        id++;
      }
    }
    return out;
  }
}

/** A direction, turned towards another by so much at most. */
function toward(a, b, most) {
  const d = clamp(a[0] * b[0] + a[1] * b[1] + a[2] * b[2], -1, 1);
  const all = Math.acos(d);
  if (all <= most) return b;
  let side = b.map((v, c) => v - a[c] * d);
  if (Math.hypot(...side) < 0.05) side = [-a[2], 0, a[0]]; // straight behind: over the right shoulder
  side = unit([side[0], side[1] * 0.4, side[2]]);
  return unit(a.map((v, c) => v * Math.cos(most) + side[c] * Math.sin(most)));
}
const ORDER = ['one', 'ring', 'over', 'both', 'left', 'right', 'scatter', 'far'];
/** How large the words of a line get in a room of w by h: [width, height] of the block with the rows that make the letters largest. */
function block(l, w, h) {
  const wide = [...l.text].reduce((a, c) => a + (c === ' ' ? 0.3 : /[\u1100-\uffdc]/.test(c) ? 0.92 : 0.52), 0) * 1.12; // in heights of a letter; one word is set larger
  let best = [0, w, h];
  for (let rows = 1; rows <= Math.min(5, l.text.split(' ').length); rows++) {
    const row = wide / rows + (rows > 1 ? 1.1 : 0); // rows are never all of a length
    const em = Math.min(w / row, h / (rows * 1.2));
    if (em > best[0]) best = [em, em * row, em * rows * 1.2];
  }
  return best.slice(1);
}
const HOST = { board: { glow: 0 } };
const reachY = (b) => Math.abs(b.ax[1]) * b.hx + Math.abs(b.ay[1]) * b.hy + Math.abs(b.az[1]) * b.hz;
const blocks = (q, e, p) => meets(q, ...e, p[0] - e[0], p[1] - e[1], p[2] - e[2]) < 0.985;
/** How far a point of the ground is from a box, seen from above. */
function near(b, x, z) {
  const [dx, dz] = [x - b.x, z - b.z];
  const [u, v] = [Math.abs(dx * b.ax[0] + dz * b.ax[2]) - b.hx, Math.abs(dx * b.az[0] + dz * b.az[2]) - b.hz];
  return u < 0 && v < 0 ? Math.max(u, v) : Math.hypot(Math.max(u, 0), Math.max(v, 0));
}
/** Points of a board that must be seen. */
function aims(b, n = 5, m = 3) {
  const out = [];
  for (let p = 0; p < n; p++) for (let q = 0; q < m; q++) {
    const [i, j] = [(p / (n - 1) - 0.5) * 0.98, 0.04 + (0.92 * q) / (m - 1)];
    out.push([b.x - Math.sin(b.facing) * b.w * i, b.y0 + b.h * j, b.z + Math.cos(b.facing) * b.w * i]);
  }
  return out;
}
/** A board as a box. */
const plate = (b) => ({ x: b.x, y: b.y0 + b.h / 2, z: b.z, ax: [Math.sin(b.facing), 0, -Math.cos(b.facing)], ay: UP, az: [Math.cos(b.facing), 0, Math.sin(b.facing)], hx: b.w / 2, hy: b.h / 2, hz: 0.2 });
const ends = (b) => [-0.5, 0.5].map((i) => [b.x - Math.sin(b.facing) * b.w * i, b.z + Math.cos(b.facing) * b.w * i]);
/** Whether two boards go through each other, seen from above. */
function crossed(a, b) {
  const [[p, q], [r, s]] = [ends(a), ends(b)];
  const side = (u, v, w) => (v[0] - u[0]) * (w[1] - u[1]) - (v[1] - u[1]) * (w[0] - u[0]);
  return side(p, q, r) * side(p, q, s) < 0 && side(r, s, p) * side(r, s, q) < 0;
}
