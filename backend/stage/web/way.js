// The one take of a song: where the camera is at every moment from the first bar to the last, where the words stand, where Velody is, and where
// the things of every scene are. All of it is worked out ahead, as tables over the song's time; whoever asks for a moment gets it, whether the
// song came there by itself, was wound there, or the page has just been opened. This file knows no page and no graphics card.
//
// The take is a chain of scenes. Each has a measure and a "down" of its own: the next scene lies inside, around, on, under or on the wall of a
// thing of the one before, so a link is no cut and no trick but a place the camera goes through. What a scene is to its neighbour is one matrix
// (size, turn, shift). The tables of a scene reach over its ends with what its neighbours do, in its own measure; smoothing them is linear, so
// both sides of a link get the very same camera.
import { boxes, build, chance, hills, KINDS, meets, Mesh, STRIDE, SURFACES } from './forms.js';
import * as singalong from './singalong.js';

export const RATE = 30; // moments a second in the tables
const TAU = Math.PI * 2;
const EYE = 1.65; // m over the ground
const CLEAR = 1.4; // m to either side of the way that stay free
const rgb = (hex) => [1, 3, 5].map((k) => parseInt(hex.slice(k, k + 2), 16) / 255);
const PAD = 5; // s that a table reaches into the neighbours
const EARLY = { into: 1.6, onto: 1.3 }; // s before such a link the next scene fills the picture already: its first line is read from there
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
const TOGETHER = 0.6; // s without a voice: when it rests less, the next line stands with the one before it
const [WIDE, TALL] = [2.8, 4.3]; // in radii, including fingertips, sway and headdress above the extended legs
const LEAST = 26; // css px: no letter of a line is smaller while it is sung
const CLOSE = 1.8; // times: so far the lens can be drawn in
const DRAWN = 0.24; // of itself in a second
const SOON = 0.8; // s: a line that begins so soon after a link is looked at from before it
const LYING = 0.003; // m that a scene lies above the thing on which it lies, so that one can tell which of the two is on top
const CLIMB = 6; // m: how high a thing is at most onto which the camera goes, or from which it comes
const MOVES = {
  walk: [EYE, EYE, 0.35, 1], glide: [1.9, 2.2, 0.6, 1.1], low: [0.7, 0.85, 0.4, 0.9], rise: [1.6, 4.6, 0.7, 1], sink: [4.8, 1.7, 0.6, 1], high: [4.4, 4.8, 0.5, 1.1], fly: [3.2, 6.5, 0.8, 1.35], push: [1.8, 1.6, 0.05, 0.75],
  still: [1.7, 1.7, 0.08, 0.35], orbit: [1.5, 2.15, 2.45, 0.85],
};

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

// ---------------------------------------------------------------- what a way is made of

const HOLE = { x: 0, y: 1.5, z: 0, w: 0.9, h: 0.9, d: 1.2, shape: 'round' };
const TOP = { y: 0.8, r: 0.5 };
const MOST = { wall: 1, shadow: 1, scatter: 2, road: 2, door: 2, wrap: 3 }; // how often lines of one song may stand like that
export const TITLE = -1; // its number among the lines
/** The lines as they stand in the space: before the first one there may be time for the title. */
export function linesOf({ lyrics = [], title = '', sleeve = false }) {
  const lines = lyrics.filter((l) => l.t != null);
  const first = lines[0]?.t ?? 0;
  if (sleeve || !title || first <= 4) return lines;
  const till = Math.min(first - 1.2, 6);
  return [{ n: TITLE, t: 0.9, end: till, text: title, chars: [...title.replace(/\s/g, '')].map(() => 0.9) }, ...lines];
}
/** What a Way needs, from what is known of a song: its measurements and lines, the description of its scenes, the screen. */
export function planned({ music, plan, screen }) {
  const scenes = [];
  plan.scenes.forEach((s, i) => {
    const own = matter(s);
    if (s.link === 'onto') lower(own, s, s.thing);
    if (plan.scenes[i - 1]?.link === 'lift') lower(own, s, s.entry, 1.1); // going backwards from it the camera looks over it
    const [thing, entry] = [own.forms[s.thing], own.forms[s.entry]];
    scenes.push({ ...s, acts: s.she ?? [], t: i ? s.t : 0, set: own.set ?? s.set ?? [], link: s.link ?? 'into', hole: thing?.hole ?? HOLE, top: thing?.top ?? TOP, own,
      from: scenes.length ? { thing: s.entry, hole: entry?.hole ?? HOLE, top: entry?.top ?? TOP, room: entry?.r ?? 1, high: entry?.high ?? 1 } : null, heartRoom: own.heart?.r, thingRoom: thing?.r, thingHigh: thing?.high });
  });
  const used = {};
  const sung = new Map();
  const lines = linesOf(music).map((l) => {
    const s = scenes.findLast((q) => q.t <= l.t + 0.6) ?? scenes[0];
    const n = sung.get(s) ?? 0;
    sung.set(s, n + 1);
    const ways = s.words?.length ? s.words : ['stand'];
    const free = (on) => on && (used[on] ?? 0) < (MOST[on] ?? Infinity);
    const on = [s.lines?.[l.n]?.on, ...ways.map((_, k) => ways[(n + k) % ways.length]), 'stand'].find(free);
    used[on] = (used[on] ?? 0) + 1;
    return { n: l.n, t: l.t, end: l.end, chars: l.chars, text: l.text, on, falls: !!s.lines?.[l.n]?.act, long: l.text.length, large: plan.large ?? 1 };
  });
  const seed = Math.floor(chance([...String(music.id ?? music.title)].reduce((a, c) => (Math.imul(a, 31) + c.codePointAt(0)) | 0, 7)) * 1e6);
  return { music: { beats: music.beats, duration: music.duration ?? music.beats.duration, along: music.along }, scenes, lines, screen, seed };
}

/** The matters and forms of a scene as the page needs them, with the opening or the upper side that a form has. */
function matter(s) {
  const matters = {};
  for (const [name, m] of Object.entries(s.matters)) {
    const [r, g, b] = rgb(m.color);
    matters[name] = { k: KINDS.indexOf(m.kind), r, g, b, glow: m.glow ?? 0, shine: m.shine ?? 0 };
    if (m.tile) matters[name].tile = SURFACES.indexOf(name) + 1;
  }
  const forms = {};
  for (const [name, all] of Object.entries(s.forms)) {
    const parts = all.filter((p) => p.kind !== 'hole');
    const hole = all.filter((p) => p.kind === 'hole').map((p) => ({ ...p }))[0];
    const deep = Math.max(0, ...parts.map((p) => p.z + p.d / 2));
    if (hole) { // what is painted on the opening lies behind it: in the same plane the two would flicker through each other
      const on = parts.filter((p) => Math.abs(p.x - hole.x) < hole.w / 2 && p.y < hole.y + hole.h && p.y + p.h > hole.y).map((p) => p.z + p.d / 2);
      hole.z = Math.max(hole.z, ...on.filter((z) => Math.abs(z - hole.z) < 0.06)) + 0.015;
    }
    const top = parts.length ? parts.reduce((a, b) => (b.y + b.h > a.y + a.h ? b : a)) : null;
    forms[name] = { parts, r: Math.max(0.3, ...parts.map((p) => Math.hypot(p.x, p.z) + Math.max(p.w, /rope|sheet|arch|ring|tube/.test(p.kind) ? 0 : p.d) / 2)), high: Math.max(0, ...parts.map((p) => p.y + p.h)),
      hole: hole ? { x: hole.x, y: hole.y + hole.h / 2, z: hole.z, w: hole.w, h: hole.h, d: Math.min(4, 0.4 + deep - hole.z + hole.w * 1.2), shape: hole.shape ?? 'round' } : null, top: top ? { y: top.y + top.h, r: Math.min(top.w, top.d) / 2 } : null };
  }
  const one = s.set?.find((q) => q.how === 'one');
  return { matters, forms, ground: s.ground, board: s.board, heart: one && forms[one.form] ? { r: forms[one.form].r * one.size, high: forms[one.form].high * one.size } : null };
}

/** A tower takes too long to climb while somebody sings: as the thing of a link it is a small one. Where else it stands in the scene it stays as it was. */
function lower(own, s, name, most = CLIMB) {
  let form = own.forms[name];
  if (!form?.top) return;
  form = own.forms[name] = { ...form, parts: form.parts.map((p) => { // and nothing of it is higher than its upper side, on which the other scene lies
    const mesh = new Mesh();
    build(mesh, { parts: [p], x: 0, y: 0, z: 0, yaw: 0, size: 1, seed: 1 }, own.matters);
    let over = -form.top.y;
    for (let v = 0; v < mesh.n; v++) over = Math.max(over, mesh.f[v * (STRIDE >> 2) + 1] - form.top.y);
    return over > 1e-3 ? { ...p, y: p.y - over } : p;
  }) };
  if (!(form.top.y > most)) return;
  const k = most / form.top.y;
  const small = (o, keys) => o && { ...o, ...Object.fromEntries(keys.map((c) => [c, o[c] * k])) };
  own.forms[name] = { ...form, r: form.r * k, high: form.high * k, top: small(form.top, ['y', 'r']), hole: small(form.hole, ['x', 'y', 'z', 'w', 'h', 'd']), parts: form.parts.map((p) => small(p, ['x', 'y', 'z', 'w', 'h', 'd'])) };
  own.set = (own.set ?? s.set ?? []).map((q) => (q.form === name ? { ...q, size: q.size / k } : q));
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

let serial = 0; // of all scenes that were ever laid, so that nothing that is built for one is taken for another

export class Way {
  /** `scenes`: [{t, end, energy, move, link, thing, hole, top, words, set, ...}]: `link` is how the camera leaves it, `thing` the form through or onto which,
   *  or out of which it goes, with its opening `hole` {x, y, z, w, h} or its upper side `top` {y, r}; `lines`: [{n, t, end, chars, on, long}]; `screen`: {w, h};
   *  `seed`: the song. `old`: the way so far: scenes that begin before second `keep` stay as they are. */
  constructor({ music, scenes, lines, screen, seed }, old = null, keep = 0) {
    Object.assign(this, { seed, screen });
    this.beats = music.beats;
    this.duration = Math.max(8, music.duration || 240);
    // Her limbs stay out before the first beat and after the last, even without a score. The invitation has its own framing.
    this.points = music.along ? [[0, music.along.from], [music.along.till, this.duration]] : [[0, this.duration]];
    this.lens = lens(screen.w, screen.h);
    const kept = old ? old.scenes.filter((s) => s.t < keep) : [];
    const last = kept.at(-1);
    const till = last ? Math.max(last.end, keep) : 0; // what is kept is kept to its end; a scene that would have begun before that begins then
    this.scenes = [...kept, ...scenes.filter((s, k) => !last || (scenes[k + 1]?.t ?? Infinity) > till + 5).map((s, k) => ({ ...s, t: k || !last ? s.t : till }))];
    if (last) this.join(this.scenes[kept.length], old.scenes[kept.length]);
    this.lines = lines;
    this.scenes.forEach((s, k) => (s.k = k));
    for (const s of this.scenes) s.id ??= ++serial;
    this.along = singalong.invited(this, music.along); // the moment in which she wants him to sing
    this.cuts(kept.length);
    this.along = singalong.settled(this, kept.length, old);
    for (const s of this.scenes.slice(kept.length)) this.route(s, s.k && s.k === kept.length ? old.scenes[s.k] : undefined);
    const from = Math.max(0, kept.length - 1); // the last that is kept gets its new neighbour's tail; what it does itself does not change
    for (let k = from; k < this.scenes.length - 1; k++) if (k >= kept.length - 1) this.fit(k);
    for (const s of this.scenes) s.small = (s.link === 'lift' && this.scenes[s.k + 1]) || this.scenes[s.k - 1]?.link === 'onto' ? s.round : 0; // it lies on something, and ends where that ends
    for (const s of this.scenes.slice(kept.length)) this.travel(s);
    for (const s of this.scenes.slice(from)) this.place(s);
    for (const s of this.scenes.slice(kept.length)) this.turns(s);
    for (const s of this.scenes.slice(kept.length)) this.great(s);
    for (const s of this.scenes.slice(kept.length)) this.words(s);
    for (const s of this.scenes.slice(from)) this.gaze(s);
    for (const s of this.scenes.slice(from)) this.look(s);
    for (let round = 0; round < 3; round++) { // each line that moves changes the way of the look to the next one
      const back = round === 1; // once from the end, so that the lines before a link lead to it
      const all = this.scenes.slice(kept.length);
      const again = (back ? all.reverse() : all).filter((s) => this.mend(s, back));
      if (!again.length) break;
      for (const s of again) this.gates(s);
      for (const s of this.scenes.slice(from)) this.gaze(s); // each begins with the look in which the one before it ends
      for (const s of this.scenes.slice(from)) this.look(s);
    }
    for (const s of this.scenes.slice(kept.length)) for (const { mates } of this.stanzas(s)) {
      const fit = clamp(1 / Math.max(...mates.map((b) => this.reaches(s, b))), 0.5, 1);
      for (const b of mates) b.fit = fit;
    }
    for (const s of this.scenes.slice(from)) this.tidy(s);
    for (const s of this.scenes.slice(from)) this.lead(s);
    for (const s of this.scenes.slice(from)) this.her(s);
    for (const s of this.scenes.slice(from)) this.track(s);
    for (const s of this.scenes.slice(from)) this.known(s);
    for (const s of this.scenes.slice(from)) this.crosses(s);
    this.zooms(kept.length ? old : null, keep);
    for (const s of this.scenes.slice(from)) this.solo(s);
  }

  /** A new scene comes in the place of one to which the camera is on its way already: out of the same thing, and along the same line on the ground. */
  join(s, was) {
    if (!s || !was) return;
    s.from = was.from;
    s.entry = was.entry;
    const form = was.own.forms[was.entry];
    if (!form) return;
    s.own = { ...s.own, forms: { ...s.own.forms, [was.entry]: form }, matters: { ...was.own.matters, ...s.own.matters } };
  }

  /** What the page needs of it, as plain data; `Way.of` makes a way of that again. */
  plain() {
    const scenes = this.scenes.map(({ raw, see, top3, hers, spots, points, heroStones, solid, ...s }) => ({ ...s, boards: s.boards.map(({ stones, ...b }) => b) }));
    return { ...this, scenes };
  }

  static of(data) {
    for (const s of data.scenes) if (s.leave) Object.setPrototypeOf(s.leave.fit, Fit.prototype);
    return Object.setPrototypeOf(data, Way.prototype);
  }

  // ---------------------------------------------------------------- when

  /** The moment of every link: on a beat, after the last word before it and not long after the next line has begun. */
  cuts(first) {
    const { scenes, lines } = this;
    const beats = this.beats?.beats ?? [];
    for (let k = Math.max(1, first); k < scenes.length; k++) {
      const s = scenes[k];
      if (k === first) { // the one before it stays as long as it was
        s.begin = lines.find((l) => l.t > (scenes[k - 1].lines.at(-1)?.t ?? s.t - 0.35))?.t ?? s.t;
        continue;
      }
      s.t = singalong.aside(this, k);
      const usual = lines.findIndex((l) => l.t >= s.t - 0.35);
      const rest = (i) => Math.min(2.5, lines[i].t - (lines[i - 1] ? this.time(lines[i - 1]).read : -9)) - 0.25 * Math.abs(lines[i].t - lines[usual].t);
      let i = usual; // the first line of the new scene; near by there may be one before which the voice takes a breath
      lines.forEach((l, q) => {
        if (usual >= 0 && !singalong.barred(this, l.t) && Math.abs(l.t - lines[usual].t) < 5 && l.t > scenes[k - 1].t + 9 && l.t < (scenes[k + 1]?.t ?? Infinity) - 9 && rest(q) > rest(i) + 0.01) i = q;
      });
      if (i !== usual) s.t += lines[i].t - lines[usual].t;
      const early = EARLY[scenes[k - 1].link] ?? 0.5;
      let [after, t] = [];
      for (let more = 0; more < 3; more++, i++) {
        const before = i < 0 ? lines.at(-1) : lines[i - 1];
        after = lines[i];
        const free = before ? (before.chars?.at(-1) ?? before.end) + 0.3 + early : -1;
        t = Math.max(s.t, free);
        if (after) t = Math.min(t, Math.max(free, after.t + early));
        if (i < 0 || !lines[i + 1] || this.time(after).read > t - 0.5) break; // else it is over before one is through the opening: it belongs to the scene before
      }
      const on = beats.filter((b) => b >= t - 0.12 && b < t + 0.75)[0];
      s.t = Math.round((on ?? t) * RATE) / RATE; // the tables of all scenes have the same moments
      s.begin = after?.t ?? s.t; // its first line, which may be sung while the camera is still on its way in
    }
    scenes.forEach((s, k) => (s.end = scenes[k + 1]?.t ?? Math.ceil((this.duration + 5) * RATE) / RATE));
    for (const s of scenes) if (!s.boards) s.lines = lines.filter((l) => l.t >= (s.k ? s.begin : -1) && l.t < (scenes[s.k + 1]?.begin ?? Infinity));
  }

  // ---------------------------------------------------------------- the way over the ground of one scene

  speed(s) {
    return lerp(1.5, 2.3, s.energy) * (MOVES[s.move]?.[3] ?? 1);
  }

  /** The line on the ground, a quarter of a metre from point to point. Every scene begins at 0 0 and goes along x. */
  route(s, was) {
    const r = (n) => chance(this.seed, s.k * 7 + n, 77);
    const [, , bend] = MOVES[s.move] ?? MOVES.glide;
    s.v = this.speed(s);
    s.side = was?.side ?? (r(1) < 0.5 ? 1 : -1); // the way turns to this side; what matters most stands there
    if (was) Object.assign(s, { points: was.points, long: was.long, exit: was.exit });
    else {
      const long = Math.max(5, s.v * (s.end - s.t - singalong.idle(this, s)) * (s.link && s.k < this.scenes.length - 1 ? 0.8 : 0.95));
      const open = bend * s.side * lerp(0.75, 1.25, r(2)) * clamp(long / 24, 0.45, s.move === 'orbit' ? 1.6 : 1.25);
      const n = Math.ceil(long / 0.25);
      const points = [[0, 0]];
      for (let k = 0; k < n; k++) {
        const u = (k + 0.5) / n;
        const a = open * (u - Math.sin(u * TAU) / TAU);
        points.push([points[k][0] + (Math.cos(a) * long) / n, points[k][1] + (Math.sin(a) * long) / n]);
      }
      s.points = points;
      s.long = long;
      s.exit = open;
    }
    const { points, long, exit: open } = s;
    const n = points.length - 1;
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
      const at = [x + f[0] * (2.2 + top.r), top.y + LYING, z + f[2] * (2.2 + top.r)];
      const m = this.aside(f, 1);
      link.fit = new Fit(s, f, UP, [at[0] - s * (f[0] * b.middle[0] + m[0] * b.middle[1]), at[1], at[2] - s * (f[2] * b.middle[0] + m[1] * b.middle[1])]);
      link.at = at;
      a.stand = { x: at[0], z: at[2], yaw: -a.exit - Math.PI / 2 };
    } else if (kind === 'lift') { // this whole scene was lying on a thing of the next
      const { top } = b.from;
      const s = a.round / top.r;
      const bx = f.map((v) => -v);
      const m = this.aside(bx, 1);
      // the thing stands behind the beginning of the next way
      const c = [-2.3 - top.r * 0.4, 0];
      link.fit = new Fit(s, bx, UP, [a.middle[0] - s * (bx[0] * c[0] + m[0] * c[1]), -s * (top.y + LYING), a.middle[1] - s * (bx[2] * c[0] + m[1] * c[1])]);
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
      const edge = p[1] > to[1] ? clamp((s.stand0.x + s.from.top.r * 1.25 - p[0]) / (to[0] - p[0]), 0, 0.7) : 0; // it comes down when it is past the edge of what it stood on
      while (g < all) {
        const u = g / all;
        head.push([lerp(p[0], to[0], u), lerp(p[1], to[1], edge ? smooth((u - edge) / (1 - edge)) : u), lerp(p[2], to[2], u)]);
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
      v[i - i0] = (1 - (0.04 + 0.09 * s.energy) * Math.cos(u * TAU)) * singalong.pace(this, s, t);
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
    singalong.level(this, s, raw, RATE);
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

  /** Orbit the performer only when no words are on the rail. Rotate the eye and its axes together, so a sidestep never jerks the lens. */
  track(s) {
    if (s.move === 'still') return;
    const start = Math.max(s.t + PAD, s.backTill), end = Math.min(this.duration, s.end - PAD);
    let from = start, length = 0, begin;
    for (const b of [...s.boards, { t0: end + 1, read: end }]) {
      const until = Math.min(b.t0 - 1, end);
      if (until - from > Math.max(6, length) && !(this.along?.place && this.along.hold[0] < until && this.along.hold[1] > from)) {
        length = until - from;
        begin = from;
      }
      from = Math.max(from, b.read + 1);
    }
    if (!length) return;
    const rail = new Float64Array(s.at.length);
    const angle = s.side * Math.min(s.move === 'orbit' ? 0.46 : 0.26, length * 0.035);
    for (let i = Math.ceil((begin - s.t) * RATE); i < (begin + length - s.t) * RATE; i++) {
      const k = (i + s.pad) * 3, d = (i + s.pad) * 5;
      const x = s.at[k] - s.she[d], z = s.at[k + 2] - s.she[d + 2];
      const r = Math.hypot(x, z);
      const u = (s.t + i / RATE - begin) / length;
      const a = angle * Math.sin(Math.PI * u) ** 2 * smooth((r - 3) / 2) * Math.min(1, 6 / Math.max(1, r));
      rail[k] = (Math.cos(a) - 1) * x - Math.sin(a) * z;
      rail[k + 1] = a;
      rail[k + 2] = (Math.cos(a) - 1) * z + Math.sin(a) * x;
    }
    const path = eased(rail, 3, 0.56);
    const stones = [...(s.solid ?? []), ...s.boards.flatMap((b) => b.stones ?? [])];
    for (let k = 0; k < path.length; k += 6) {
      if (!path[k + 1]) continue;
      const x = s.at[k] + path[k], z = s.at[k + 2] + path[k + 2];
      if (stones.some((q) => near(q, x, z) < 0.9 && Math.abs(q.y - s.at[k + 1]) < reachY(q) + 0.6)) return;
    }
    for (let k = 0; k < path.length; k += 3) {
      const a = path[k + 1];
      if (!a) continue;
      s.at[k] += path[k];
      s.at[k + 2] += path[k + 2];
      for (const v of [s.looks, s.ups]) {
        const x = v[k], z = v[k + 2];
        v[k] = x * Math.cos(a) - z * Math.sin(a);
        v[k + 2] = x * Math.sin(a) + z * Math.cos(a);
      }
    }
  }

  /** Hold the stage axis through the phrase, letting the actual bearing of the lens carry part of the turn. */
  viewpoint(t, s = this.scene(t)) {
    const length = Math.min(this.duration, s.end) - s.t;
    if (length < 8 || s.move === 'still') return 0;
    const call = this.along?.place && this.along.hold;
    const free = call ? smooth(Math.max(call[0] - t, t - call[1]) / 5) : 1;
    const orbit = s.move === 'orbit' || (!s.hook && (s.k + this.seed) % 3 === 0);
    const apex = s.hook ? 0.65 : orbit ? 0.49 : 0.4;
    const u = (t - s.t) / length;
    const turn = smooth((u - 0.08) / (apex - 0.11)) * smooth((0.93 - u) / (0.9 - apex));
    if (!turn || !free) return 0;
    const at = this.read(s, 'at', t), she = this.read(s, 'she', t, [0, 0, 0, 0, 0], 5);
    const x = she[0] - at[0], z = she[2] - at[2];
    const drift = z / Math.max(4, Math.hypot(x, z));
    const arc = Math.min(orbit ? 2.8 : s.hook ? 0.58 : 1.42, length * 0.135);
    return free * turn * (s.side * arc + 0.28 * drift);
  }

  place(s) {
    s.pad = Math.round(PAD * RATE);
    s.at = eased(this.reach(s, 'raw', 3), 3, 0.52);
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
      if (!best || worth > best.worth) best = { worth, read, gap };
    });
    s.backTill = best.gap > 2 ? best.read : Math.max(least, (first.chars?.at(-1) ?? first.end) + 0.2); // no rest long enough: it comes round from line to line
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
    for (let i = s.pad; i < s.n + s.pad; i += 12) eyes.push([s.at[i * 3], s.at[i * 3 + 1], s.at[i * 3 + 2], this.ahead(s, s.t + (i - s.pad) / RATE), (i - s.pad) / RATE < 7 ? 3 : 1]); // it is what one sees first
    const all4 = eyes.reduce((a, e) => a + e[4], 0);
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
        const item = { name: set.form, parts: form.parts, x, y: 0, z, yaw: Math.PI / 2 - Math.atan2(face[2] - z, face[0] - x), size: set.size * size };
        const all = set.moves === 'turning' ? [column(x, z, r, high)] : boxes(item, s.own.matters);
        if (this.stopped(s, x, z, r * 0.8)) continue;
        if (way.some((e) => Math.hypot(e[0] - x, e[2] - z) < r + 3 && all.some((b) => b.y - reachY(b) < e[1] + 0.6 && b.y + reachY(b) > e[1] - 1.2 && near(b, e[0], e[2]) < CLEAR))) continue;
        let score = 0;
        for (const [ex, ey, ez, a, weight] of eyes) {
          const d = Math.hypot(x - ex, z - ez);
          const side = Math.abs(turned(Math.atan2(z - ez, x - ex) - a));
          if (side > Math.atan(tx) * 1.5 + Math.atan(r / d) * 0.5) continue;
          score += Math.min(1, high / d / ty, d / wants * 1.2) * (1 - 0.5 * smooth(side / Math.atan(tx))) * weight / all4;
        }
        score *= 0.55 + 0.45 * size;
        if (!best || score > best.score) best = { score, item, r, high, all };
      }
      if (best && best.score > 0.22) break;
    }
    if (!best) return void (s.heartRoom = 0);
    Object.assign(s, { hero: best.item, heroStones: best.all, heart: [best.item.x, best.item.z], heartRoom: best.r, heartHigh: best.high });
  }

  /** The ground of the next scene as it stands before the camera in this one. */
  wall({ leave, exit }) {
    const f = level(exit);
    return { x: leave.at[0] + f[0], y: 0, z: leave.at[2] + f[2], ax: [-f[2], 0, f[0]], ay: UP, az: f, hx: 60, hy: 60, hz: 1, m: HOST.board };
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
    const solid = (s.solid = []); // the great things that stand for certain
    if (s.hero) solid.push(...s.heroStones);
    for (const [at, name] of [[s.stand, s.thing], [s.stand0, s.from?.thing]]) if (at && s.own.forms[name]) solid.push(...boxes({ parts: s.own.forms[name].parts, ...at, y: 0, size: 1 }, s.own.matters));
    if (s.leave?.kind === 'tilt') solid.push(this.wall(s)); // the next ground stands there already
    const small = (stones, point, turn, k) => solid.push(...(stones ?? []).map((q) => {
      const [x, y, z] = point([q.x, q.y, q.z]);
      return { ...q, x, y, z, ax: turn(q.ax), ay: turn(q.ay), az: turn(q.az), hx: q.hx * k, hy: q.hy * k, hz: q.hz * k };
    }));
    const [prev, next] = [this.scenes[s.k - 1], this.scenes[s.k + 1]]; // on the things of the links the great ones of the neighbours are seen in small
    if (s.leave?.kind === 'onto') small(next.heroStones, (p) => s.leave.fit.point(p), (p) => s.leave.fit.turn(p), s.leave.fit.s);
    if (prev?.leave.kind === 'lift') small(prev.heroStones, (p) => prev.leave.fit.back(p), (p) => prev.leave.fit.unturn(p), 1 / prev.leave.fit.s);
    singalong.room(this, s, (e, p) => solid.some((q) => blocks(q, e, p)));
    const done = [];
    const verses = this.verses(s);
    for (const [q, lines] of verses.entries()) {
      const left = this.turning(s, verses.slice(q));
      const past = done.slice(-3);
      let best = singalong.within(this, s, lines[0]) ? singalong.board(this, lines, block) : this.scout(s, lines, past, solid, left);
      for (const on of ['stand', 'hang']) if (best.score < -1.5 && best.on !== on) { // something is before it wherever it could stand so: perhaps not if it stands otherwise
        const other = this.scout(s, [{ ...lines[0], on }, ...lines.slice(1)], past, solid, left);
        if (other.score > best.score) best = other;
      }
      done.push(best);
      let y = best.y0 + best.h;
      lines.forEach((l, i) => { // one under the other on the same plane
        const { t0, t1, read } = this.time(l);
        const [w, h, em] = best.parts[i];
        y -= h;
        s.boards.push({ ...best, parts: undefined, n: l.n, t0, t1, read, w, h, em, y0: y, verse: lines[0].n, whole: { w: best.w, h: best.h, y0: best.y0 } });
      });
    }
    for (const v of this.stanzas(s)) this.stones(v);
    this.gates(s);
    const all = this.stanzas(s);
    all.forEach((v, i) => { // when it may be seen: from the end of the one before it, until another needs its place
      const shown = Math.min(v.t0 - 0.3, Math.max(v.t0 - (v.scatter ? 3 : 1.6), i ? all[i - 1].t1 - 0.15 : v.t0 - 3));
      for (const b of v.mates) Object.assign(b, { shown, till: Infinity });
    });
    all.forEach((v, i) => {
      const o = all.slice(i + 1).find((q) => Math.hypot(v.x - q.x, v.z - q.z) < (v.w + q.w) * 0.3 || crossed(v, q));
      if (o) for (const b of v.mates) b.till = Math.max(v.t1 + 0.4, o.mates[0].shown - 0.4);
    });
    singalong.shows(this, all);
  }

  /** How far the camera can still turn from the first of these stanzas on until it has to look where the scene is left: only while nobody sings. */
  turning(s, verses) {
    if (!s.leave) return Infinity;
    const soon = Math.min(s.end + 0.3, (this.scenes[s.k + 1]?.begin ?? Infinity) + 0.2);
    const turn = (rest) => ((QUICK * Math.PI) / 180) * 0.8 * Math.max(0.1, rest);
    const read = (v) => this.time(v.at(-1)).read;
    return verses.reduce((a, v, i) => a + (i ? 0.3 + turn(v[0].t + 0.1 - read(verses[i - 1])) : 0), turn(soon - read(verses.at(-1))));
  }

  /** The lines of a scene as they are read: a quick one stands under the one before it, for nobody can look somewhere else every two seconds. */
  verses(s) { // under a line whose letters come down stands none
    const out = [];
    for (const l of s.lines) {
      const v = out.at(-1);
      const all = v?.reduce((a, q) => a + q.long, l.long);
      if (v && !singalong.within(this, s, l) && !singalong.within(this, s, v[0]) && !v.at(-1).falls && v.length < 3 && all < 80 && l.t - this.time(v.at(-1)).read < TOGETHER && v[0].t > s.t) v.push(l);
      else out.push([l]);
    }
    return out;
  }

  /** From when to when a line is sung, and when its last letter has been. */
  time(l) {
    const next = this.lines.find((o) => o.t > l.t)?.t ?? Infinity;
    const last = l.chars?.at(-1);
    const t1 = Math.max(l.t + 0.9, Math.min(next, (last ?? l.end) + 0.6));
    return { t0: l.t, t1, read: Math.min(t1, (last ?? l.end - 0.3) + 0.15) };
  }

  /** The boards that stand together, each time as one of their common size; `mates` are the boards themselves. */
  stanzas(s) {
    const out = new Map();
    for (const b of s.boards) out.set(b.verse, (out.get(b.verse) ?? []).concat(b));
    return [...out.values()].map((mates) => ({ ...mates[0], ...mates[0].whole, t1: mates.at(-1).t1, read: mates.at(-1).read, mates }));
  }

  /** What a stanza stands on, for the way: it belongs to its first line. */
  stones(v) {
    v.mates.forEach((b) => (b.stones = this.host(b).flatMap((it) => boxes(it, HOST))));
  }

  /** A gate, or a wall, through which another line can not be read is none. */
  gates(s) {
    const all = this.stanzas(s);
    all.forEach((v, i) => {
      if (!v.stones.length) return;
      const hides = all.slice(Math.max(0, i - 4), i + 5).some((o) => o.verse !== v.verse && [0, 0.25, 0.5, 0.75, 1].some((u) => {
        const e = this.read(s, 'at', lerp(o.t0, o.t1, u));
        return aims(o, 17, 5).some((p) => v.stones.some((q) => blocks(q, e, p)));
      }));
      if (!hides) return;
      const down = v.y0 - Math.min(v.y0, 0.6);
      for (const b of v.mates) {
        Object.assign(b, { on: 'stand', curve: 0, y0: b.y0 - down, whole: { ...b.whole, y0: v.y0 - down } });
        delete b.scatter;
      }
      this.stones(v);
    });
  }

  /** What a line needs to stand on, as a form of the place: a wall, a pillar, a gate, a beam. */
  host(b) {
    if (b.n !== b.verse) return [];
    b = { ...b, ...b.whole };
    const k = b.fit ?? 1;
    const [w, h] = [b.w * k, b.h * k];
    const foot = b.y0 + (b.h - h) / 2;
    const top = foot + h;
    const parts = { wall: [{ kind: 'block', w: w * 1.16, h: top + h * 0.16, d: 0.35, z: -0.21 }, { kind: 'block', w: w * 1.19, h: 0.3, d: 0.5, z: -0.21 }, { kind: 'block', w: w * 1.19, h: 0.16, d: 0.55, y: top + h * 0.16, z: -0.21 }], shadow: [{ kind: 'block', w: w * 1.3, h: top + h * 0.2 + 0.3, d: 0.35, z: -0.21 }], wrap: [{ kind: 'post', w: 2 / b.curve - 0.08, d: 2 / b.curve - 0.08, h: top + 2.5, z: -1 / b.curve }],
      door: [{ kind: 'arch', w: b.w * 1.18 + 0.6, h: top * 1.25 + 1, d: 0.7 }] }[b.on]
      ?? (b.y0 > 0.45 && b.on === 'stand' ? [{ kind: 'block', w: w * 1.02, h: b.y0 - 0.02, d: 0.5 }] : []);
    if (!parts.length) return [];
    return [{ name: 'host', parts: parts.map((p) => ({ x: 0, y: 0, z: 0, turn: 0, tilt: 0, matter: 'board', ...p })), x: b.x, y: 0, z: b.z, yaw: Math.PI / 2 - b.facing, size: 1, seed: b.n * 31 + 5, when: b.t0 }];
  }

  /** Tries places as somebody would who looks for the best angle, and takes the best. */
  scout(s, lines, past, solid, left) {
    const [l] = lines;
    const { t0 } = this.time(l);
    const { t1, read: till } = this.time(lines.at(-1));
    const long = Math.max(...lines.map((q) => q.long));
    const largest = Math.max(...lines.map((q) => q.large));
    const { tx, ty } = this.lens;
    const tall = tx < ty;
    const at = (t) => this.read(s, 'at', t);
    const [A, M, B] = [at(t0 - 0.05), at((t0 + t1) / 2), at(t1)];
    const hM = this.ahead(s, (t0 + t1) / 2);
    const mode = l.on === 'road' && M[1] < 2.8 ? 'stand' : l.on; // on the ground it can only be read from above
    const seen = past.at(-1);
    const prev = seen ? null : this.scenes[s.k - 1]; // through a link the camera still looks at the last line of the scene before
    const old = prev?.boards.at(-1);
    let looked = seen ? Math.atan2(seen.z - A[2], seen.x - A[0]) : this.ahead(s, t0);
    if (old && old.read > s.t - 1.5) {
      const e = this.read(prev, 'at', old.read);
      const d = prev.leave.fit.unturn([old.x - e[0], 0, old.z - e[2]]);
      if (Math.hypot(d[0], d[2]) > 0.3) looked = Math.atan2(d[2], d[0]);
    }
    let read = seen?.read ?? (old && old.read > s.t - 1.5 ? old.read : s.t - 1); // since when it may turn
    if (prev?.leave.kind === 'out') { // it looks straight at the opening until it is through
      const f = prev.leave.fit.unturn(level(prev.exit));
      [looked, read] = [Math.atan2(f[2], f[0]), s.t];
    }
    const able = ((QUICK * Math.PI) / 180) * 0.8 * Math.max(0.1, Math.min(3, t0 + 0.1 - read)); // how far the camera can turn until it is sung
    const inward = Math.atan2(s.heart[1] - M[2], s.heart[0] - M[0]);
    // In a narrow frame compose the stanza and the dancer together, on the same sides throughout a scene.
    const margin = smooth((1.6 - tx / ty) / 0.4) * this.grown((t0 + till) / 2);
    const share = Math.min(0.94 - 0.3 * margin, (tall ? 0.94 : long > 22 ? 0.9 : 0.76) * largest);
    const before = this.scenes[s.k - 1]?.leave;
    const door = before?.kind === 'into' && t0 < s.t + SOON ? before : null; // it is read through the opening already
    const leaving = s.leave && lines.at(-1).n === s.lines.at(-1).n && s.end - t1 < 2.4 + (EARLY[s.leave.kind] ?? 0) ? s.leave : null; // the last one stands where the way goes on
    const goal = leaving && !/out|lift/.test(leaving.kind) ? Math.atan2(leaving.at[2] - M[2], leaving.at[0] - M[0]) : s.exit; // where the camera has to look in the end
    const eye = (A[1] + B[1]) / 2;
    const over = leaving && /into|onto/.test(leaving.kind) ? Math.min(4, (s.thingHigh ?? 0) + 0.2) : t0 < s.backTill ? Math.min(CLIMB, s.from.high + 0.2) : 0; // above the thing through which one leaves, or out of which one has come
    const above = /stand|hang/.test(mode) ? [0, ...(over > 0 ? [over] : []), ...(s.heartHigh < CLIMB ? [s.heartHigh + 0.2] : [])] : [0]; // or over whatever would hide it
    const foot = (h) => (mode === 'hang' ? Math.max(1.1, eye - h * 0.1) : mode === 'float' ? 0.22 : /wall|shadow/.test(mode) ? Math.max(0.6, eye - h * 0.42) : mode === 'road' ? 0.1 : Math.max(0.1, eye - h * 0.6));
    const own = lines.map((q) => { // from where each of them is read
      const { t0: a, read: b } = this.time(q);
      return [at(a), at(b)];
    });
    const point = this.screen.h / 2 / ty; // css px of what is one m large and one m away
    const tries = [];
    const middle = s.move === 'orbit' ? hM + turned(inward - hM) * 0.5 : hM;
    const turns = (door ? [0, 0.12, 0.25] : [0.1, 0.22, 0.36, 0.52, 0.72, 1]).flatMap((v) => [middle - v, middle + v]);
    if (Math.abs(turned(goal - middle)) > 0.2) for (const v of [0.12, 0.3, 0.5]) turns.push(goal - v, goal + v);
    if (Math.abs(turned(looked - middle)) > 0.5) for (const v of [0.05, 0.35, 0.65, 0.95, 1.3]) turns.push(looked + v, looked - v); // it has to come round first, line by line
    for (const a of turns) for (const near of [4.2, 5.5, 7.5, 10, 13]) for (const twist of /wall|shadow/.test(mode) ? [0.2, 0.42, 0.6] : [0, 0.2, 0.38]) for (const large of [1, 0.74, 0.55]) for (const up of above) {
      const side = turned(a - middle) < 0 ? -1 : 1;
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
      const away = own.map(([p, q]) => [p, q].map((e) => Math.hypot(x - e[0], z - e[2])));
      const parts = lines.map((q, i, _, c = lerp(close, Math.min(...away[i]), 0.7)) => block(q, (2 * tx * share * large * c) / Math.max(0.8, slant(M)), (2 * ty * c * large * Math.min(0.8, (tall ? 0.44 : 0.5) * largest + 0.1 * (lines.length - 1))) / lines.length));
      const [w, h] = [Math.max(...parts.map((q) => q[0])), parts.reduce((a, q) => a + q[1], 0)];
      let score = (large - 1) * 6 - (up > 0 ? 0.5 + 6 * Math.max(0, (up + h - eye) / close / ty - 1.1) : 0) + 4 * Math.min(1, dB / dA, dA / dB) + 0.8 * least - 0.6 * Math.abs(turned(aA - looked)) - 8 * Math.max(0, Math.abs(turned(aA - looked)) - able - 0.12) - 0.5 * Math.abs(turned(aB - aA)) - 0.3 * Math.abs(turned(aB - this.ahead(s, t1))) - (leaving ? 0.8 * Math.abs(turned(aB - goal)) : 0) - 13 * Math.max(0, Math.abs(turned(aB - goal)) - left) + 0.35 * chance(this.seed, l.n * 8 + side, Math.round(near * 4 + a * 50));
      score -= 4 * Math.max(0, ...parts.map((q, i) => 1 - (q[2] * point * CLOSE * 0.8) / Math.max(...away[i]) / LEAST));
      const me = { x, z, w, h, parts, facing, large, y0: Math.max(up, foot(h)), t0, t1, n: l.n, verse: l.n, on: mode, curve: 1 / (w * 0.52) };
      if (door) score -= 3 * Math.max(0, (w * 0.5) / (dA) - DOOR * 0.46 / Math.max(0.5, -A[0]));
      for (const [o, room] of [[s.stand, s.thingRoom], [s.stand0, s.from?.room]]) if (o) { // the camera comes down on the thing of a link, or up from it: no wall is so near to that
        const along = clamp((o.x - x) * -Math.sin(facing) + (o.z - z) * Math.cos(facing), -w * 0.6, w * 0.6);
        if (Math.hypot(o.x - x + Math.sin(facing) * along, o.z - z - Math.cos(facing) * along) < (room ?? 1) + 1.2) score -= 7;
      }
      for (const o of past) { // not behind the last one, nor through it
        if (crossed(me, o)) score -= 4;
        if (cutBy(me, o.stones)) score -= 9; // what another stands on
        for (const p of [A, M, B]) {
          const [d, e] = [Math.hypot(x - p[0], z - p[2]), Math.hypot(o.x - p[0], o.z - p[2])];
          const apart = Math.abs(turned(Math.atan2(z - p[2], x - p[0]) - Math.atan2(o.z - p[2], o.x - p[0])));
          const free = apart - Math.atan(w / 2 / d) - Math.atan(o.w / 2 / Math.max(e, 1));
          if (free < 0 && e < d + 1 && apart < 1.4) score -= 1.1 * Math.min(1, -free * 2);
        }
      }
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
      tries.push({ score, me, side, d: close });
    }
    tries.sort((a, b) => b.score - a.score);
    let best = null;
    const eyes = [A, at(lerp(t0, t1, 0.25)), M, at(lerp(t0, t1, 0.75)), B];
    for (const { score: hoped, me, side, d } of tries) { // what stands before it only takes from its worth
      if (best && hoped <= best.score) break;
      let score = hoped - (mode !== 'door' && this.passes(s, me, t0 - 8) ? (/wall|shadow/.test(mode) ? 9 : 2.4) : 0);
      if (best && score <= best.score) continue;
      const least = best?.score ?? -Infinity; // no need to look on when it is worth less already
      const points = aims(me, 5, 3);
      const walls = past.flatMap((o) => o.stones);
      for (const e of eyes) for (const p of score > least ? points : []) {
        if (solid.some((q) => blocks(q, e, p))) score -= 1.1; // or behind a great thing
        if (walls.some((q) => blocks(q, e, p))) score -= 0.85; // behind the wall of another
      }
      if (score <= least) continue;
      const stones = mode === 'stand' && me.y0 <= 0.45 ? [] : this.host(me).flatMap((it) => boxes(it, HOST));
      if (stones.length && s.boards.some((o) => cutBy(o, stones))) score -= 9; // nor through any other
      if (stones.length) for (const o of past) for (const u of [0, 0.5, 1]) { // nor before it
        const e = at(lerp(o.t0, o.t1, u));
        for (const p of aims(o)) if (stones.some((q) => blocks(q, e, p))) score -= 0.8;
      }
      if (leaving?.at && leaving.kind !== 'out') { // and not before the thing of the link
        const p = [leaving.at[0], Math.max(0.5, leaving.at[1]), leaving.at[2]];
        for (const u of [0.2, 0.9]) if (blocks(plate(me), at(lerp(t1, s.end, u)), p)) score -= 2;
      }
      if (!best || score > best.score) best = { score, x: me.x, y0: me.y0, z: me.z, w: me.w, h: me.h, large: me.large, parts: me.parts, facing: me.facing, side, d };
    }
    best ??= { score: -9, y0: foot(7 * ty), x: M[0] + Math.cos(hM) * 10, z: M[2] + Math.sin(hM) * 10, w: 18 * tx * share, h: 7 * ty, parts: lines.map((q) => block(q, 18 * tx * share, (7 * ty) / lines.length)), facing: hM + Math.PI, side: 1, d: 9 };
    if (mode === 'road' && best.h > eye * 0.78) {
      best.parts = best.parts.map(([w, h, em]) => [w, (h * eye * 0.78) / best.h, (em * eye * 0.78) / best.h]);
      best.h = eye * 0.78;
    }
    const { y0 } = best;
    const b = { n: l.n, verse: l.n, t0, t1, read: till, on: mode, ...best, pan: s.side * tx * 0.25 * margin, curve: mode === 'wrap' ? 1 / (best.w * 0.52) : 0 };
    if (mode === 'scatter') b.scatter = { eye: at(t0 - 0.35), deep: 0.55 }; // seen from here, and from nowhere else, the letters are the line
    if (mode === 'shadow') { // a lamp stands to the side of the camera's way; before it hangs a tangle that throws the line on the wall
      const [nx, nz] = [Math.cos(best.facing), Math.sin(best.facing)];
      b.scatter = { eye: [best.x + nx * best.w * 0.75 - nz * best.side * best.w * 0.5, y0 + best.h * 1.15, best.z + nz * best.w * 0.75 + nx * best.side * best.w * 0.5], deep: 0.35 };
    }
    if (mode === 'road') b.scatter = { eye: at(lerp(t0, t1, 0.35)), deep: 0 };
    b.stones = this.host(b).flatMap((it) => boxes(it, HOST));
    return b;
  }

  /** Whether the way leads through a board, from a moment on. */
  passes(s, b, from) {
    const [ux, uz] = [-Math.sin(b.facing), Math.cos(b.facing)];
    const [nx, nz] = [Math.cos(b.facing), Math.sin(b.facing)];
    const half = b.w * (/wall|shadow/.test(b.on) ? 0.66 : 0.5) + 0.7; // the wall is wider than what is written on it
    let last = null;
    for (let i = Math.max(0, Math.round((from - s.t) * RATE)) + s.pad; i < s.n + s.pad; i += 6) {
      const [dx, dz] = [s.at[i * 3] - b.x, s.at[i * 3 + 2] - b.z];
      const side = dx * nx + dz * nz;
      if (Math.abs(dx * ux + dz * uz) < half && (Math.abs(side) < 0.7 || (last !== null && last * side < 0))) return true;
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
    if (after) { // the world turns when the last word has been read, and before the first of the next scene
      const [last, first] = [boards.at(-1)?.read ?? -Infinity, this.scenes[s.k + 1].lines?.[0]?.t ?? Infinity];
      after.late = clamp(last + 0.1 - (s.end - 2.5), 0, clamp(first - 0.4 - (s.end + 0.3), 0, after.kind === 'tilt' ? 2.2 : 1));
    }
    let b = -1;
    const all = [...boards, ...(this.scenes[s.k + 1]?.boards ?? []).filter((o) => o.t0 < s.end + SOON).map((o) => ({ ...o, far: true }))];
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
        const m = [s.heart[0] - e[0], 0, s.heart[1] - e[2]];
        const height = lerp((s.heartHigh ?? 2.4) * 0.55, 1.65, this.grown(t));
        m[1] = Math.min(height - e[1], Math.hypot(...m) * 0.4);
        const d = Math.hypot(...m) || 1;
        mix(m.map((v) => v / d), 0.85 * smooth((60 - d) / 30));
      }
      const o = all[b];
      if (o?.far && /into|onto/.test(after.kind) && t > o.t0 - 1) { // the first line of the next scene, seen from here
        look = after.fit.turn(aimed(o, t, after.fit.back(e)));
      } else if (o && !o.far && t < (o === boards.at(-1) && EARLY[after?.kind] ? o.read : o.t1 + 0.2)) {
        look = aimed(o, t, e);
      } else if (after && t > s.end - (EARLY[after.kind] ? 4 : 2.4)) {
        if (after.kind === 'into' || after.kind === 'onto') {
          const p = after.kind === 'into' ? after.at.map((v, c) => v + after.into[c] * after.w * 2) : after.fit.point([5, 0.9, 0]);
          look = unit(p.map((v, c) => v - e[c]));
        } else if (after.kind === 'out') look = f;
        else if (after.kind === 'lift') { // down at what is getting small, and up again when there is something to read
          const down = t < (this.scenes[s.k + 1].lines?.[0]?.t ?? Infinity) - 1.3;
          look = down ? unit([s.middle[0] - e[0], 0.4 - e[1], s.middle[1] - e[2]].map((v, c) => v + f[c] * 11)) : f;
        }
      }
      if (after?.kind === 'under') { // it turns over on its way through the surface
        const a = smooth((t - s.end - after.late + 2.1) / 4.2) * Math.PI;
        const r = [-f[2], 0, f[0]];
        if (a > 0) [look, up] = [unit(look.map((v, c) => lerp(v, f[c] - UP[c] * 0.12, smooth((t - s.end - after.late + 2.8) / 2)))), UP.map((v, c) => v * Math.cos(a) + r[c] * Math.sin(a))];
      } else if (after?.kind === 'tilt') {
        const a = (smooth((t - s.end - after.late + 2.7) / 3) * Math.PI) / 2; // it looks where the next way leads before it is there
        if (a > 0) [look, up] = [f.map((v, c) => v * Math.cos(a) + UP[c] * Math.sin(a)), f.map((v, c) => -v * Math.sin(a) + UP[c] * Math.cos(a))];
      }
      if (before?.kind === 'under') {
        const a = (1 - smooth((t - s.t - before.late + 2.1) / 4.2)) * Math.PI;
        if (a > 1e-6) [look, up] = [unit(look.map((v, c) => lerp(v, level(0)[c] + UP[c] * 0.12, 1 - smooth((t - s.t - before.late - 0.3) / 1.6)))), [0, Math.cos(a), -Math.sin(a)]];
      } else if (before?.kind === 'tilt') {
        const a = ((1 - smooth((t - s.t - before.late + 2.7) / 3)) * Math.PI) / 2;
        const x = level(0);
        if (a > 1e-6) [look, up] = [x.map((v, c) => v * Math.cos(a) - UP[c] * Math.sin(a)), x.map((v, c) => v * Math.sin(a) + UP[c] * Math.cos(a))];
      } else if (t < Math.min(s.backTill, (boards[0]?.t0 ?? Infinity) - 0.4, s.t + 5)) { // at what all of that was
        const back = before.kind === 'out' ? [-e[0], s.from.hole.y - e[1], -e[2]] : [s.stand0.x - e[0], s.from.top.y - e[1], s.stand0.z - e[2]];
        look = unit(back.map((v, c) => v + (c ? 0 : -0.4)));
      }
      looks.set(singalong.gaze(this, s, t, e) ?? look, i * 3);
      ups.set(up, i * 3);
    }
    // It turns so early that it is there when a line begins, but not before the one before it has been read; and never quicker than is pleasant.
    const most = ((QUICK / RATE) * Math.PI) / 180;
    all.filter((o) => !o.far || /into|onto/.test(after.kind)).forEach((o, k) => {
      const from = Math.round((o.t0 - 0.35 - s.t) * RATE);
      const least = Math.max(0, Math.round((Math.max(all[k - 1]?.read ?? -1, singalong.leaves(this, s, o.t0)) - s.t) * RATE));
      if (from > least && from < s.n) { // with no time for anything between two lines it turns straight from the one to the other, and a song begins with its title before one's eyes
        const [a, b] = [least, from].map((i) => looks.slice(i * 3, i * 3 + 3));
        const rest = (Math.acos(clamp(a[0] * b[0] + a[1] * b[1] + a[2] * b[2], -1, 1)) / most) * 1.7 > from - least;
        const held = !s.k && !k && o.t0 < 3 ? b : k && rest ? a : null;
        if (held) for (let i = least; i < from; i++) looks.set(held, i * 3);
      }
      for (let i = Math.min(s.n - 2, from - 1); i >= least; i--) looks.set(toward(looks.slice(i * 3 + 3, i * 3 + 6), looks.slice(i * 3, i * 3 + 3), most * 0.9), i * 3);
    });
    let was = s.k ? before.fit.unturn(this.scenes[s.k - 1].see.slice(-3)) : null;
    for (let i = 0; i < s.n; i++) {
      if (was) looks.set(toward(was, looks.slice(i * 3, i * 3 + 3), most), i * 3);
      was = looks.slice(i * 3, i * 3 + 3);
    }
  }

  look(s) {
    s.looks = eased(this.reach(s, 'see', 3, true), 3, 0.5);
    s.ups = eased(this.reach(s, 'top3', 3, true), 3, 0.5);
  }

  /** A line that has been sung leaves when it would stand over or behind one that is read. */
  tidy(s) {
    const area = (cam, o) => {
      const c = [[-0.5, 0], [0.5, 0], [-0.5, 1], [0.5, 1]].map(([i, j]) => this.seen(cam, [o.x - Math.sin(o.facing) * o.w * i, o.y0 + o.h * j, o.z + Math.cos(o.facing) * o.w * i]));
      if (c.every((p) => p[2] < 0.3)) return null;
      const [x, y] = [c.map((p) => p[0] / Math.max(0.3, p[2])), c.map((p) => p[1] / Math.max(0.3, p[2]))];
      return [Math.min(...x), Math.min(...y), Math.max(...x), Math.max(...y)];
    };
    const all = this.stanzas(s);
    all.forEach((b, i) => {
      for (const o of all.slice(i + 1, i + 5)) {
        if (b.mates[0].till < o.mates[0].shown) break;
        const over = [0, 0.35, 0.7, 1].some((u) => {
          const cam = this.at(lerp(o.t0 - 0.2, o.t1, u), s);
          const [p, q] = [area(cam, b), area(cam, o)];
          return p && q && Math.min(p[2], q[2]) - Math.max(p[0], q[0]) > 0 && Math.min(p[3], q[3]) - Math.max(p[1], q[1]) > 0;
        });
        if (over) giveWay(b, o);
      }
    });
    const next = this.scenes[s.k + 1]; // and what is still seen of it behind the first lines of the next scene
    for (const o of next?.boards ? this.stanzas(next).slice(0, 2) : []) for (const b of all) {
      const over = [0, 0.5, 1].some((u) => {
        const cam = this.at(lerp(o.t0 - 0.2, o.t1, u), next);
        const [p, q] = [area(this.through(cam, next, false), b), area(cam, o)];
        return p && q && Math.min(p[2], q[2]) - Math.max(p[0], q[0]) > 0 && Math.min(p[3], q[3]) - Math.max(p[1], q[1]) > 0;
      });
      if (over) giveWay(b, o);
    }
  }

  /** Whether something of radius r at a point is to be seen, and is larger than a point of the screen. */
  sees(cam, p, r) {
    const [x, y, z] = this.seen(cam, p);
    const { tx, ty } = this.lens;
    return z > -r && r / Math.max(z, r) > 0.004 && Math.abs(x) - z * tx * 1.04 < r * Math.hypot(1, tx) && Math.abs(y) - z * ty * 1.04 < r * Math.hypot(1, ty);
  }

  /** Whether the camera, in the measure of a scene, is through the opening or the surface by which it leaves it. */
  passed({ leave }, { eye }) {
    if (leave.kind === 'under') return eye[1] < 0;
    const d = (eye[0] - leave.at[0]) * leave.into[0] + (eye[2] - leave.at[2]) * leave.into[2];
    return leave.kind === 'into' ? d > 0 : d < 0;
  }

  /** What is up for her in a scene: where the world turns over she turns with it. */
  upright(s, t) {
    const [prev] = [this.scenes[s.k - 1]];
    const turn = ({ kind, she, fit, into }) => {
      const a = /under|tilt/.test(kind) ? (smooth((t - she + 0.7) / 1.4) * Math.PI) / (kind === 'tilt' ? 2 : 1) : 0;
      const to = kind === 'tilt' ? fit.y : into;
      return a && UP.map((v, c) => v * Math.cos(a) + to[c] * Math.sin(a));
    };
    if (/under|tilt/.test(prev?.leave.kind) && t < prev.leave.she + 0.7) return prev.leave.fit.unturn(turn(prev.leave) || UP);
    return (s.leave && turn(s.leave)) || UP;
  }

  /** How long a scene and the next one are drawn together: nothing comes into the picture or goes out of it at once. `leave.from`: since when the next one
   *  lies there; its place was not to be seen just before. `leave.till`: until when this one is there; then one has turned away from it. */
  known(s) {
    const { leave } = s;
    if (!leave) return;
    const next = this.scenes[s.k + 1];
    leave.from = s.t - PAD;
    leave.till = next.end;
    if (/into|onto/.test(leave.kind)) {
      const r = leave.kind === 'into' ? Math.hypot(leave.w, leave.h) / 2 : s.top.r;
      for (let t = next.t - 0.5; t > s.t; t -= 0.1) if (!this.sees(this.at(t, s), leave.at, r)) {
        leave.from = t;
        break;
      }
    } else if (/out|lift/.test(leave.kind)) {
      const { hole, top } = next.from;
      const [p, r] = leave.kind === 'out' ? [[0, hole.y, 0], Math.hypot(hole.w, hole.h) / 2] : [[next.stand0.x, top.y + top.r * 0.25, next.stand0.z], top.r * 1.2];
      for (let t = next.t + 2; t < next.end; t += 0.1) if (!this.sees(this.at(t, next), p, r)) {
        leave.till = t;
        break;
      }
      const cam = this.at(next.t, next);
      leave.reach = Math.hypot(...cam.eye.map((v, c) => v - p[c])) * leave.fit.s; // from here the air of that scene begins
    }
  }

  /** The camera while a stanza is sung, five times a second for each of its lines: [{t, eye, up, line}]; watch() turns it to them. */
  stands(s, mates) {
    const out = [];
    mates.forEach((b, line) => {
      for (let t = b.t0; t < b.read; t += 0.2) out.push({ t, line, eye: this.read(s, 'at', t), up: unit(this.read(s, 'ups', t)) });
    });
    return out;
  }

  /** Those with their look: [{eye, look, up, line}], worked out as gaze() will do it, no quicker than is pleasant. `from`: {t, look}, since when it may turn
   *  to them, and from where. */
  watch(stands, mates, from) {
    let { look, t: last } = from;
    return stands.map(({ t, eye, up, line }) => {
      look = toward(look, aimed(mates[line], t, eye), ((QUICK * Math.PI) / 180) * 0.9 * Math.max(0, t - 0.1 - last)); // it starts and arrives softly: that takes a moment
      last = Math.max(last, t - 0.1);
      const d = look[0] * up[0] + look[1] * up[1] + look[2] * up[2];
      return { eye, look, up: unit([up[0] - d * look[0], up[1] - d * look[1], up[2] - d * look[2]]), line: mates[line] };
    });
  }

  /** How badly a stanza can be read as the camera sees it, 0 when all of it is in the picture, before everything else and large enough. */
  fault(s, cams, mates, stones, enough = Infinity) {
    const { tx, ty } = this.lens;
    const point = this.screen.h / 2 / ty;
    const each = new Map(mates.map((b) => [b, 1 / cams.filter((c) => c.line === b).length])); // a short line counts as much as a long one
    const points = new Map(mates.map((b) => [b, aims({ ...b, w: b.w * 1.03 }, 5, 3)]));
    const plates = new Map(mates.map((b) => [b, plate(b)]));
    const door = this.scenes[s.k - 1]?.leave;
    const outside = (e, p) => { // seen from before the opening, it is beside it
      if (door?.kind !== 'into' || e[0] > -0.05) return false;
      const u = -e[0] / Math.max(0.1, p[0] - e[0]);
      const [y, z] = [(lerp(e[1], p[1], u) - door.entry) / door.entry, lerp(e[2], p[2], u) / (DOOR / 2)];
      return door.shape === 'round' ? Math.hypot(y, z) > 1 : Math.max(Math.abs(y), Math.abs(z)) > 1;
    };
    let bad = 0;
    for (const cam of cams) {
      const all = points.get(cam.line);
      const { eye, look, up } = cam;
      const right = cross3(look, up);
      let [lost, wide] = [0, 0];
      for (const p of all) {
        const [a, b, c] = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
        const far = a * look[0] + b * look[1] + c * look[2];
        const [x, y] = [Math.abs((a * right[0] + b * right[1] + c * right[2]) / far) / tx, Math.abs((a * up[0] + b * up[1] + c * up[2]) / far) / ty];
        wide = Math.max(wide, x, y);
        if (far < 0.5 || x > 0.98 || y > 0.98 || outside(cam.eye, p) || stones.some((o) => blocks(o, cam.eye, p))) lost++;
      }
      for (const o of stones) if (inFront(o, eye, plates.get(cam.line))) lost++; // also what is so small that it is between those points
      const px = ((cam.line.em ?? 1) * point) / Math.max(0.5, this.seen(cam, all[7])[2]);
      bad += each.get(cam.line) * (Math.min(1, lost / all.length) + Math.max(0, 1 - (px * clamp(0.88 / wide, 1, CLOSE * 0.9)) / LEAST));
      if (bad > enough) break;
    }
    return bad;
  }

  /** From where the look comes to the first line of a scene, and since when: {t, look}. */
  comes(s, first) {
    const prev = this.scenes[s.k - 1];
    const old = /into|onto/.test(prev?.leave.kind) && prev.boards.at(-1);
    if (old) return { t: old.read, look: prev.leave.fit.unturn(aimed(old, old.read, this.read(prev, 'at', old.read))) }; // through the link, from the last one of the scene before
    const t = clamp(first ? first.t0 - 0.4 : s.t, s.t, Math.max(s.t, Math.min(s.backTill, s.t + 5)));
    return { t, look: unit(this.read(s, 'looks', t)) };
  }

  /** Lines that would be read badly get another place near by, or become smaller; from the first to the last, or `back` from the last. True when one has moved. */
  mend(s, back = false) {
    let moved = false;
    const all = this.stanzas(s);
    let from = this.comes(s, all[0]);
    const { leave } = s;
    const beyond = /into|onto/.test(leave?.kind) && this.stanzas(this.scenes[s.k + 1])[0];
    const after = beyond && { t0: beyond.t0, x: leave.fit.point([beyond.x, 0, beyond.z])[0], z: leave.fit.point([beyond.x, 0, beyond.z])[2] }; // the next one after its last, seen through the link
    const strain = (v, next, e) => { // by how much more it has to turn from one line to the next than there is time for
      const [a, b] = [v, next].map((o) => Math.atan2(o.z - e[2], o.x - e[0]));
      return Math.max(0, Math.abs(turned(a - b)) - ((QUICK * Math.PI) / 180) * 0.8 * Math.max(0.1, next.t0 - v.read));
    };
    for (let k = 0; k < all.length; k++) {
      const i = back ? all.length - 1 - k : k;
      const v = all[i];
      if (back) from = i ? { t: -Infinity, look: from.look } : this.comes(s, v); // the one before it will follow
      const rest = all.filter((o) => o !== v);
      const stones = [...s.solid, ...rest.flatMap((o) => o.stones)];
      const stands = this.stands(s, v.mates);
      const cams = this.watch(stands, v.mates, from);
      const now = this.fault(s, cams, v.mates, stones);
      const start = from;
      const on = (cam) => ({ t: v.read, look: cam.look });
      from = on(cams.at(-1));
      const e = this.read(s, 'at', (v.t0 + v.read) / 2);
      const ends = this.read(s, 'at', v.read);
      const out = leave?.kind === 'out' && { t0: s.end - 0.4, x: ends[0] + leave.into[0] * 20, z: ends[2] + leave.into[2] * 20 }; // backwards through an opening it has to look straight at it, or one sees past its edge
      const next = all[i + 1] ?? (out || (after?.t0 > v.read - 0.5 ? after : null));
      const hard = next ? strain(v, next, ends) : 0;
      if ((now < BADLY && hard < 0.15) || v.along) continue;
      let best = { bad: now, cost: now * WORSE + 8 * hard };
      const first = best.cost;
      let tried = 0;
      const round = (x, z) => turned(Math.atan2(z, x) - Math.atan2(v.z - e[2], v.x - e[0]));
      const turns = [round(start.look[0], start.look[2]), ...(next ? [round(next.x - ends[0], next.z - ends[2])] : [])].filter((a) => Math.abs(a) > 0.08); // also where the look comes from, and where it has to go next
      // On a narrow screen each sidestep can turn the next stanza further back. Keep the approach to the next opening ahead of her.
      const forward = v.pan && EARLY[leave?.kind] ? this.ahead(s, (v.t0 + v.read) / 2) : null;
      const places = turns.length ? [...PLACES, ...turns.flatMap((a) => PLACES.filter((m) => Math.abs(m.round) < 0.2).map((m) => ({ ...m, round: a + m.round, cost: m.cost + 0.3 * Math.abs(a) })))].sort((a, b) => a.cost - b.cost) : PLACES;
      for (const move of places) {
        if (move.cost >= best.cost) break; // they come in the order of what they cost
        const mates = displaced(v, e, move);
        const [there] = this.stanzas({ boards: mates });
        if (forward !== null && Math.abs(turned(Math.atan2(there.z - e[2], there.x - e[0]) - forward)) > 1.1) continue;
        const least = move.cost + (next ? 8 * strain(there, next, ends) : 0); // so much it costs in any case; there is time to look at the next one
        if (least >= best.cost) continue;
        const own = this.host(mates[0]).flatMap((it) => boxes(it, HOST));
        if (this.stopped(s, there.x, there.z, 0.5) || this.passes(s, there, v.t0 - 8) || rest.some((o) => cutBy(there, o.stones) || (own.length && cutBy(o, own)))) continue;
        let cost = least + 0.4 * Math.max(0, Math.hypot(there.x - e[0], there.z - e[2]) - 18);
        if (rest.some((o) => crossed(o, there))) cost += 1; // then the one that has been read gives way
        if (own.length && rest.some((o) => [0.1, 0.5, 0.9].some((u) => { // and it does not stand before another
          const eye = this.read(s, 'at', lerp(o.t0, o.read, u));
          return aims(o).some((p) => own.some((q) => blocks(q, eye, p)));
        }))) cost += 5;
        if (cost >= best.cost) continue;
        if (++tried > (best.bad > 0.2 ? 1500 : 300)) break; // there is none
        const seen = this.watch(stands, mates, start);
        const bad = this.fault(s, seen, mates, stones, (best.cost - cost) / WORSE);
        if (cost + bad * WORSE < best.cost) best = { cost: cost + bad * WORSE, bad, mates, last: seen.at(-1) };
      }
      if (!best.mates || best.cost > first * 0.8) continue;
      v.mates.forEach((b, k) => {
        delete b.scatter;
        Object.assign(b, best.mates[k]);
      });
      this.stones(v);
      [all[i]] = this.stanzas({ boards: v.mates }); // for the others it stands there now
      from = on(best.last);
      moved = true;
    }
    return moved;
  }

  /** How much of the picture a board needs while it is sung, 1 when it just fits in. */
  reaches(s, o) {
    const { tx, ty } = this.lens;
    let most = 0;
    for (const t of [0.12, 0.4, 0.7, 1].map((u) => lerp(o.t0, o.read, u))) {
      const cam = this.at(t, s);
      const c = this.seen(cam, [o.x, o.y0 + o.h / 2, o.z]);
      if (c[2] < 1 || Math.abs(c[0] / c[2]) > tx) continue; // the camera is still coming; smaller letters would not help
      for (const [i, j] of [[-0.5, 0], [0.5, 0], [-0.5, 1], [0.5, 1]]) {
        const p = this.seen(cam, [o.x - Math.sin(o.facing) * o.w * i, o.y0 + o.h * j, o.z + Math.cos(o.facing) * o.w * i]);
        most = Math.max(most, p[2] < 0.5 ? 9 : Math.abs(p[0] / p[2]) / tx / 0.95, p[2] < 0.5 ? 9 : Math.abs(p[1] / p[2]) / ty / 0.95);
      }
    }
    return most;
  }

  /** How far the lens is drawn in, 1 for its widest, at every moment of the song: a line that is sung while the camera is still far away is brought near, and
   *  the lens opens as the camera comes. As far in as the whole stanza, and she, stay in the picture; wide wherever nobody sings and where a scene is left. */
  zooms(old, keep) {
    const { tx, ty } = this.lens;
    const n = Math.ceil(this.duration * RATE) + 1;
    const z = (this.near = new Float64Array(n).fill(1));
    // One slow push on the dramatic accent, released before a crossing. The bounds below have the last word.
    for (const s of this.scenes) {
      if (!s.hook && s.move !== 'push') continue;
      const length = Math.min(s.end, this.duration) - s.t;
      if (length < 9) continue;
      const peak = s.t + length * (s.hook ? 0.42 : 0.62);
      const span = Math.min(5, length * 0.34);
      for (let i = Math.ceil((peak - span) * RATE); i < (peak + span) * RATE; i++) {
        z[i] += (s.hook ? 0.14 : 0.1) * smooth(1 - Math.abs(i / RATE - peak) / span);
      }
    }
    let sung = 0; // up to here the picture belongs to the lines before
    for (const s of this.scenes) for (const { mates } of this.stanzas(s)) {
      const [a, e] = [mates[0].t0, mates.at(-1).read];
      for (let i = Math.max(sung, Math.ceil((a - SOON) * RATE)); i < Math.min(n, a * RATE); i++) z[i] = CLOSE; // on the way to it
      const from = Math.max(0, Math.ceil(a * RATE));
      for (let i = from; i < Math.min(n, (e + 0.3) * RATE); i++) {
        const cam = this.at(i / RATE, s);
        let most = 0;
        for (const o of mates) for (const [u, v] of [[-0.5, 0], [0.5, 0], [-0.5, 1], [0.5, 1]]) {
          const q = this.seen(cam, [o.x - Math.sin(o.facing) * o.w * o.fit * u, o.y0 + o.h * v, o.z + Math.cos(o.facing) * o.w * o.fit * u]);
          most = Math.max(most, q[2] < 0.5 ? 9 : Math.max(Math.abs(q[0]) / q[2] / tx, Math.abs(q[1]) / q[2] / ty));
        }
        const h = this.read(s, 'she', i / RATE, [0, 0, 0, 0, 0], 5);
        const q = this.seen(cam, [h[0], h[1] + h[4] + h[3], h[2]]);
        const p = this.grown(i / RATE);
        const hers = q[2] < 0.5 ? 0 : Math.max((Math.abs(q[0]) + h[3] * lerp(0.4, WIDE, p)) / q[2] / tx, (Math.abs(q[1] + h[3] * (TALL / 2 - 1) * p) + h[3] * lerp(0.4, TALL / 2, p)) / q[2] / ty);
        const own = clamp(Math.min(0.9 / most, p ? 0.91 / hers : hers < 1 ? 1 / hers : CLOSE), 1, CLOSE);
        z[i] = i < sung ? Math.min(z[i], own) : own;
      }
      sung = Math.max(sung, Math.ceil((e + 0.3) * RATE));
    }
    // Frame the dancer between lines too. Leave room for the actual sole and the headdress on a leap.
    for (let i = 0; i < n; i++) {
      const t = i / RATE, weight = this.grown(t);
      if (!weight) continue;
      const s = this.scene(t);
      const [x, y, depth, r, jump] = this.read(s, 'she', t, [0, 0, 0, 0, 0], 5);
      const cam = this.at(t, s);
      if (cam.up[1] < 0.85) continue;
      const [u, v, d] = this.seen(cam, [x, y + jump, depth]);
      if (d < 2 * r) continue;
      const extent = Math.max((Math.abs(u) + WIDE * r) / tx, (Math.max(-v, v + TALL * r) + 0.15 * r) / ty);
      z[i] = Math.min(z[i], lerp(CLOSE, Math.max(0.72, 0.9 * d / extent), weight));
    }
    const k = 1 + DRAWN / RATE; // no quicker than a hand turns the ring
    for (let i = 1; i < n; i++) z[i] = Math.min(z[i], z[i - 1] * k);
    for (let i = n - 2; i >= 0; i--) z[i] = Math.min(z[i], z[i + 1] * k);
    singalong.still(this, z, RATE);
    this.near = eased(z, 1, 0.43);
    if (old) for (let i = 0; i < Math.min(n, old.near.length, (keep + 5) * RATE); i++) this.near[i] = lerp(old.near[i], this.near[i], smooth((i / RATE - keep) / 5)); // from what it is now to what it will be
  }

  zoom(t) {
    const x = clamp(t * RATE, 0, this.near.length - 1.001);
    const i = Math.floor(x);
    return lerp(this.near[i], this.near[i + 1], x - i);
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
    const put = (t, x, y, z, r = R, deed = undefined) => spots.push({ t, x, y, z, r, deed }); // `deed`: the line at which she does something with the great thing, 0 between lines
    const forward = (t) => {
      const c = this.at(t + 0.6, s);
      const l = Math.hypot(c.look[0], c.look[2]) || 1;
      const side = -s.side;
      return [c.eye[0] + (c.look[0] / l) * 6 - (c.look[2] / l) * 6 * tx * 0.32 * side, 0, c.eye[2] + (c.look[2] / l) * 6 + (c.look[0] / l) * 6 * tx * 0.32 * side];
    };
    const acts = s.acts;
    const free = acts.filter((a) => !a.at);
    let done = 0;
    const rest = (from, to) => { // nobody sings: she does with the great thing what the scene is about, if one can see it, or she goes ahead
      for (let t = from; t < to; t += 1.8) {
        const act = s.hero && (free[done % Math.max(1, free.length)] ?? acts[0])?.act;
        const cam = this.at(t + 0.9, s);
        const deed = act && this.deed(s, act, cam.eye);
        const q = deed && this.seen(cam, [deed.p[0], deed.p[1] + deed.r, deed.p[2]]);
        if (!q || q[2] < 3 || Math.abs(q[0] / q[2]) > tx * 0.85 || Math.abs(q[1] / q[2]) > ty * 0.85) put(t, ...forward(t));
        else {
          put(t, ...deed.p, deed.r, 0);
          t += 2.6;
          done++;
        }
      }
    };
    const before = this.scenes[s.k - 1]?.leave;
    if (before && /into|under|tilt|onto/.test(before.kind)) put(s.t - 9, 6.5, 0, -1.6 * s.side);
    else if (before) { // she comes out of the small world as small as she was in it
      const last = this.scenes[s.k - 1].spots.at(-1);
      put(s.t - 9, ...before.fit.back([last.x, last.y, last.z]), last.r / before.fit.s);
      if (before.kind === 'out') {
        const { hole } = s.from;
        put(s.t + 0.5, -hole.w * 0.3, hole.y - hole.h * 0.45, 0, last.r / before.fit.s); // through the opening after the camera
        put(s.t + 0.95, hole.w * 1.5, hole.y - hole.h * 0.45, 0, last.r / before.fit.s);
      }
      if (before.kind === 'out') put(s.t + 1.5, 3, 0, Math.min(4, s.from.room + 1.6) * s.side); // before the thing out of which she came, well clear of its front
      else put(s.t + 0.9, ...forward(s.t + 1.8));
    } else put(s.t - 9, ...forward(s.t + 1));
    const verses = this.stanzas(s);
    verses.forEach((o, i) => {
      if (o.along) return; // then she is where the moment wants her
      const next = verses[i + 1];
      const [w, h] = [o.w * o.fit, o.h * o.fit];
      let best = null;
      const [nx, nz] = [Math.cos(o.facing), Math.sin(o.facing)];
      const tries = [];
      for (const side of [-1, 1]) for (const front of [0.6, 2, 3.6, 5]) for (const off of [0.36, 0.5, 0.66, 0.82]) tries.push([side * (off * w + R), 0, front]);
      if (/stand|wall|float/.test(o.on)) for (const side of [-0.3, 0, 0.32]) tries.push([side * w, o.y0 + h * 0.98, 0.15]);
      for (const front of [2.6, 4]) for (const side of [-0.34, 0, 0.34]) tries.push([side * w, 0, front]);
      const frames = [0.15, 0.6, 1].map((u) => this.at(lerp(o.t0, o.t1, u), s));
      const before = [...(s.solid ?? []), ...s.boards.flatMap((q) => q.stones ?? []), plate(o)];
      const own = s.hero && acts.find((a) => o.mates.some((b) => b.n === a.at));
      const deed = own && this.deed(s, own.act, frames[1].eye);
      if (deed) tries.push([null, deed.p, deed.r]);
      for (const [side, y, front] of tries) {
        const p = side === null ? y : [o.x - nz * side + nx * front, y, o.z + nx * side + nz * front];
        const R = side === null ? front : 0.8;
        let score = (side === null ? 3.5 : 0) + 0.25 * chance(this.seed, o.n, Math.round(side * 9 + front * 5)) + (y > 0 ? 0.25 : 0);
        for (const cam of frames) {
          const q = this.seen(cam, [p[0], p[1] + R, p[2]]);
          if (q[2] < 2.2) { score -= 3; continue; }
          const [mx, my, mr] = [q[0] / q[2], q[1] / q[2], (R * 1.4) / q[2]]; // with her hat and what she does
          score -= 2.4 * Math.max(0, (Math.abs(mx) + mr) / tx - 0.97) + 2.4 * Math.max(0, (Math.abs(my) + mr) / ty - 0.95);
          score += 1.5 * Math.min(mr / Math.min(tx, ty), 0.34) - 4 * Math.max(0, mr / Math.min(tx, ty) - 0.7);
          const c = [[-0.5, 0], [0.5, 0], [-0.5, 1], [0.5, 1]].map(([a, b]) => this.seen(cam, [o.x - nz * w * a, o.y0 + h * b, o.z + nx * w * a])); // not on the words
          const [x0, x1, y0, y1] = [Math.min(...c.map((v) => v[0] / v[2])), Math.max(...c.map((v) => v[0] / v[2])), Math.min(...c.map((v) => v[1] / v[2])), Math.max(...c.map((v) => v[1] / v[2]))];
          const [ox, oy] = [Math.min(mx + mr, x1) - Math.max(mx - mr, x0), Math.min(my + mr, y1) - Math.max(my - mr, y0)];
          if (ox > 0 && oy > 0) score -= 1.2 * Math.min(1, (Math.min(ox, oy) / mr) * 0.8) + (y === 0 || side === null ? 5 : 1) * Math.min(1, ((ox * oy) / (x1 - x0) / (y1 - y0)) * 4); // sitting on them hides none
          if (before.some((g) => blocks(g, cam.eye, [p[0], p[1] + R * 1.2, p[2]]))) score -= 2.5; // nobody sees her there
        }
        if (!best || score > best.score) best = { score, p, r: R, deed: side === null ? own.at : undefined };
      }
      put(o.t0 - 0.35, ...best.p, best.r, best.deed);
      if ((next?.t0 ?? s.end) - o.t1 > 2.4) rest(o.t1 + 0.5, (next?.t0 ?? s.end) - 1.6);
    });
    if (!s.boards.length) rest(s.t + 1.5, s.end - 2);
    const [open, shut] = [s.t + (before ? (/out|lift/.test(before.kind) ? 2.4 : 1) : 0), s.end - (s.leave ? (s.leave.kind === 'onto' ? 1.8 : 3.4) : 0)];
    for (const [a, b] of this.points) for (const [i, o] of [null, ...verses].entries()) { // line by line, and before the first one
      const [p, q] = [Math.max(a, open, o ? o.t0 - 0.3 : -Infinity), Math.min(b, shut, (verses[i]?.t0 ?? Infinity) - 0.3)];
      if (q - p < 0.7) continue;
      for (let start = p; start < q; ) {
        const end = q - start > 4 ? start + 3 : q;
        const at = this.floor(s, start, end, o && o.read > start ? o : null);
        if (at) {
          for (let k = spots.length - 1; k > 0; k--) if (spots[k].t > start - 0.8 && spots[k].t < end - 0.4) spots.splice(k, 1);
          put(start - 0.7, at.x, at.y, at.z, at.r);
        }
        start = end;
      }
    }
    spots.sort((a, b) => a.t - b.t);
    singalong.comes(this, s, spots, put, forward);
    const after = s.leave;
    if (after) { // she is the first through it
      const f = level(s.exit);
      const k = after.fit.s;
      if (after.kind === 'into') {
        for (const p of spots) if (p.t > s.end - 10) { // nobody comes from behind an opening to go into it
          const d = (p.x - after.at[0]) * f[0] + (p.z - after.at[2]) * f[2] + p.r + 0.4;
          if (d > 0) [p.x, p.z] = [p.x - f[0] * d, p.z - f[2] * d];
        }
        const before = -Math.max(1.6, 0.6 / k); // small enough she waits before the opening, and goes through it
        put(s.end - 3.2, ...after.fit.point([before, 0.1, 0]), R * k);
        put(s.end - 1.7, ...after.fit.point([5.5, 0, -1.4]), R * k);
      }
      else if (after.kind === 'under') put(s.end - 2.6, ...after.fit.point([6.5, 0, -1.8]));
      else if (after.kind === 'tilt') put(s.end - 1.4, ...after.fit.point([7.5, 0, -1.4 * this.scenes[s.k + 1].side]));
      else if (after.kind === 'onto') put(s.end - 1.6, ...after.fit.point([6.5, 0, -1.6 * this.scenes[s.k + 1].side]), R * k);
      else if (after.kind === 'out') put(s.end - 2.2, after.at[0] + f[0] * 5.5 - f[2] * 1.3, 0, after.at[2] + f[2] * 5.5 + f[0] * 1.3);
      else {
        const t = s.end - 2.2;
        const { eye, look } = this.at(t, s);
        put(t, eye[0] + look[0] * 9, 0, eye[2] + look[2] * 9);
      }
    }
    s.spots = spots;
    s.deeds = spots.filter((p) => p.deed !== undefined).map((p) => ({ t: p.t + 0.35, n: p.deed }));
    s.hers = new Float64Array(s.n * 5);
    let j = 0;
    for (let i = 0; i < s.n; i++) {
      while (j < spots.length - 1 && spots[j + 1].t <= s.t + i / RATE) j++;
      s.hers.set([spots[j].x, spots[j].y, spots[j].z, spots[j].r, 0], i * 5);
    }
    for (let q = 1; q < spots.length; q++) {
      const far = Math.hypot(spots[q].x - spots[q - 1].x, spots[q].z - spots[q - 1].z);
      if (far < 1.5 || spots[q].r !== R || this.grown(spots[q].t) || spots[q].deed == null) continue;
      const [a, n] = [Math.round((spots[q].t - s.t - 0.5) * RATE), RATE];
      for (let i = Math.max(0, a); i < Math.min(s.n, a + n); i++) s.hers[i * 5 + 4] = Math.max(s.hers[i * 5 + 4], Math.sin(((i - a) / n) * Math.PI) ** 2 * Math.min(0.65, far * 0.09));
    }
  }

  /** When she goes over from a scene into the next one. */
  crosses(s) {
    const { leave } = s;
    if (!leave) return;
    const next = this.scenes[s.k + 1];
    leave.she = leave.kind === 'onto' ? s.end - 1.2 : s.end;
    if (!/into|out|under/.test(leave.kind)) return;
    if (leave.kind === 'out') { // after the camera, as soon as she is on the other side; what she does there later does not matter
      while (leave.she < s.end + 1 && this.read(next, 'she', leave.she, [0, 0, 0, 0, 0], 5)[0] <= 0) leave.she += 1 / RATE;
      return;
    }
    const beyond = (p) => (leave.kind === 'under' ? p[1] < 0 : (p[0] - leave.at[0]) * leave.into[0] + (p[2] - leave.at[2]) * leave.into[2] > 0);
    while (leave.she > s.end - 4 && beyond(this.read(s, 'she', leave.she, [0, 0, 0, 0, 0], 5))) leave.she -= 1 / RATE;
  }

  /** Room to reserve for the solo, 0..1. */
  grown(t) {
    let most = 0;
    for (const [a, b] of this.points) most = Math.max(most, smooth((t - a + 0.7) / 0.5) * smooth((b + 0.6 - t) / 0.5));
    return most;
  }

  /** Leave the whole reach in frame without shrinking a dance to fit a distant lyric board. The feet stay on the ground. */
  solo(s) {
    const { tx, ty } = this.lens;
    const target = new Float64Array(s.n * 3);
    const basis = new Float64Array(s.n * 4);
    const before = this.scenes[s.k - 1]?.leave;
    const call = this.along?.place && this.along.hold;
    for (let i = 0; i < s.n; i++) {
      const t = s.t + i / RATE;
      let weight = this.grown(t);
      if (before) weight *= before.kind === 'lift' ? smooth((t - s.t - 0.2) / 0.7) : smooth((t - s.t - (before.kind === 'out' ? 3.5 : 1)) / 2);
      if (s.leave) weight *= s.leave.kind === 'lift' ? smooth((s.end - t - 0.2) / 0.7) : smooth((s.end - t - 2.6) / 2);
      if (call) weight *= smooth(Math.max(call[0] - t, t - call[1]) / 1.6);
      if (!weight) continue;
      const j = (i + s.pad) * 5;
      const h = s.she;
      const cam = this.at(t, s);
      const [u, v, d] = this.seen(cam, [h[j], h[j + 1] + h[j + 4], h[j + 2]]);
      if (d < 1 || cam.up[1] < 0.85) continue;
      weight *= smooth(d - 1) * smooth((cam.up[1] - 0.85) / 0.1);
      const zoom = this.zoom(t), right = cross3(cam.look, cam.up);
      const height = ty * d / zoom, width = tx * d / zoom;
      const wanted = Math.min(height * (s.hook || s.move === 'orbit' ? 0.25 : 0.19), width * 0.24);
      let radius = Math.min(Math.max(h[j + 3], wanted), (height * 0.92 - v) / TALL, width * 0.32);
      let board, distance = 0.65;
      for (const b of s.boards) {
        const gap = Math.max(b.t0 - t, t - b.read, 0);
        if (gap < distance) {
          board = b;
          distance = gap;
          if (!gap) break;
        }
      }
      let side = u < 0 ? -1 : 1, inner = 0;
      if (board) {
        const foot = (board.on === 'stand' && board.whole.y0 > 0.45) || /wall|wrap|shadow/.test(board.on);
        const line = this.frame(cam, board, foot ? board.whole : board);
        if (line && line[3] * d >= v && line[0] * d < width && line[2] * d > -width) {
          const below = foot ? 0 : (line[1] * d - v) / TALL;
          side = Math.sign(board.pan) || side;
          const boundary = (side > 0 ? line[2] : -line[0]) * d;
          const beside = (width * 0.96 - boundary) / (WIDE + 2);
          radius = Math.min(radius, Math.max(Math.min(wanted, height * 0.12), beside, below));
          if (radius > below) inner = Math.max(0, boundary + 2 * radius);
        }
      }
      if (radius <= 0) continue;
      const edge = width * 0.96 - WIDE * radius;
      const x = clamp(inner ? side * Math.max(u * side, inner) : u, -edge, edge);
      // A lift changes metres per pixel very quickly. Ease the composition, not the distances in those metres.
      target[i * 3] = x / width * weight;
      target[i * 3 + 1] = radius / width * weight;
      target[i * 3 + 2] = weight;
      basis[i * 4] = width;
      basis[i * 4 + 1] = u;
      basis[i * 4 + 2] = right[0];
      basis[i * 4 + 3] = right[2];
    }
    const soft = eased(target, 3, 0.24);
    for (let i = 0; i < s.n; i++) {
      const k = i * 4, weight = target[i * 3 + 2];
      if (!weight) continue;
      const j = (i + s.pad) * 5;
      const scale = basis[k] / soft[i * 3 + 2];
      const aside = (soft[i * 3] * scale - basis[k + 1]) * weight;
      s.she[j] += aside * basis[k + 2];
      s.she[j + 3] = lerp(s.she[j + 3], soft[i * 3 + 1] * scale, weight);
      s.she[j + 2] += aside * basis[k + 3];
    }
  }

  /** A spot on the ground from which her dance is seen whole without crossing the words. */
  floor(s, from, till, o) {
    const { tx, ty } = this.lens;
    const frames = [0, 0.25, 0.5, 0.75, 1].map((u) => {
      const cam = this.at(lerp(from, till, u), s);
      return { ...cam, line: o && this.frame(cam, o) };
    });
    const { eye, look } = frames[2];
    const l = Math.hypot(look[0], look[2]) || 1;
    const [ux, uz] = [look[0] / l, look[2] / l];
    const tries = [];
    for (const far of [3.6, 4.5, 6, 8, 11, 15]) for (const u of [-0.8, -0.62, -0.42, -0.2, 0, 0.2, 0.42, 0.62, 0.8]) {
      const x = eye[0] + (ux - uz * u * tx) * far, z = eye[2] + (uz + ux * u * tx) * far;
      const y = this.ground(s, x, z, s.ground?.relief);
      for (const r of [0.8, 0.62, 0.48, 0.36]) tries.push([x, y, z, r]);
    }
    const stones = [...(s.solid ?? []), ...s.boards.filter((b) => b.t0 < till + 1).flatMap((b) => b.stones ?? [])];
    let best = null;
    for (const [x, y, z, r] of tries) {
      if (s.small && Math.hypot(x - s.middle[0], z - s.middle[1]) > s.round - r) continue;
      if (stones.some((q) => q.y + q.hy > y + 0.3 && q.y - q.hy < y + 3 * r && near(q, x, z) < r)) continue;
      let score = 0;
      for (const cam of frames) {
        const [a, b, far] = this.seen(cam, [x, y, z]);
        if (far < 3.4 * r) { score -= 8; continue; }
        const [x0, x1, y0, y1] = [(a - WIDE * r) / far, (a + WIDE * r) / far, (b - 0.1 * r) / far, (b + TALL * r) / far];
        score -= 30 * (Math.max(0, x1 - tx * 0.92) + Math.max(0, -tx * 0.92 - x0) + Math.max(0, y1 - ty * 0.9) + Math.max(0, -ty * 0.84 - y0));
        const size = r / far / Math.min(tx, ty);
        score += 8 * Math.min(size, 0.3) - 22 * Math.max(0, 0.15 - size);
        if (!cam.line) score -= 1.5 * Math.abs(a / (far * tx) - 0.16 * s.side);
        else if (a * s.side < 0) score -= o.pan ? 6 : 0.7;
        if (cam.line) {
          const [ox, oy] = [Math.min(x1, cam.line[2]) - Math.max(x0, cam.line[0]), Math.min(y1, cam.line[3]) - Math.max(y0, cam.line[1])];
          if (ox > 0 && oy > 0) score -= 3 + (45 * ox * oy) / ((cam.line[2] - cam.line[0]) * (cam.line[3] - cam.line[1]));
        }
        if (stones.some((q) => blocks(q, cam.eye, [x, y + 1.6 * r, z]))) score -= 3;
      }
      if (!best || score > best.score) best = { score, x, y, z, r };
    }
    return best;
  }

  /** The part of the picture that a board takes: [left, bottom, right, top]. */
  frame(cam, o, area = o) {
    const [w, h] = [area.w * o.fit, area.h * o.fit];
    const y = area.y0 + (area.h - h) * (o.on === 'hang' ? 1 : /wall|wrap/.test(o.on) ? 0.5 : 0);
    const c = [[-0.5, 0], [0.5, 0], [-0.5, 1], [0.5, 1]].map(([i, j]) => this.seen(cam, [o.x - Math.sin(o.facing) * w * i, y + h * j, o.z + Math.cos(o.facing) * w * i]));
    if (c.some((p) => p[2] < 0.3)) return null;
    const [x, v] = [0, 1].map((k) => c.map((p) => p[k] / p[2]));
    return [Math.min(...x), Math.min(...v), Math.max(...x), Math.max(...v)];
  }

  /** Where she is when she does something with the great thing of a scene, seen from `eye`: {p, r}. She is as large there as her face needs. */
  deed(s, act, eye) {
    const { x, z } = s.hero;
    const [r, high] = [s.heartRoom, s.heartHigh];
    const d = Math.hypot(eye[0] - x, eye[2] - z) || 1;
    const [ux, uz] = [(eye[0] - x) / d, (eye[2] - z) / d]; // from it to the camera
    const [vx, vz] = [-uz * s.side, ux * s.side];
    const at = (front, side, y) => {
      const p = [x + ux * front + vx * side, y, z + uz * front + vz * side];
      return { p, r: clamp(Math.hypot(eye[0] - p[0], eye[2] - p[2]) * this.lens.ty * 0.17, 0.8, 2.4) };
    };
    if (act === 'on') return at(0, 0, high);
    if (act === 'push') return at(r * 0.45, r * 0.95 + 0.7, 0);
    if (act === 'behind') return at(-r * 0.3, r * 0.92, 0);
    if (act === 'above') return at(r * 0.5, 0, high + 1.4);
    if (act === 'inside') return at(r * 0.2, 0, Math.max(0, high * 0.3 - 0.8));
    return at(r + 1.6, 0, 0); // before
  }

  her(s) {
    s.she = eased(this.reach(s, 'hers', 5), 5, 0.46);
    const n = s.she.length / 5;
    const { tx, ty } = this.lens;
    const keep = Math.max(3.4, 1 / (0.6 * Math.min(tx, ty))); // so many of her own radii: nearer to the lens she would fill the picture
    const [prev, next] = [this.scenes[s.k - 1], this.scenes[s.k + 1]];
    const lines = [ // what is read while this table lasts, in the measure of this scene: its two ends, and half its height
      ...s.boards.map((b) => [b, (p) => p, 1]),
      ...(prev?.boards ?? []).filter((b) => b.read > s.t - PAD).map((b) => [b, (p) => prev.leave.fit.back(p), 1 / prev.leave.fit.s]),
      ...(next?.boards ?? []).filter((b) => b.t0 < s.end + PAD).map((b) => [b, (p) => s.leave.fit.point(p), s.leave.fit.s]),
    ].map(([b, to, size]) => {
      const h = b.h * b.fit;
      const y = b.y0 + (b.h - h) * (b.on === 'hang' ? 1 : /wall|wrap/.test(b.on) ? 0.5 : 0) + h / 2; // as verses.js sets it on its board
      return { t0: b.t0, read: b.read, half: (h / 2) * size, ends: [-0.5, 0.5].map((u) => to([b.x - Math.sin(b.facing) * b.w * b.fit * u, y, b.z + Math.cos(b.facing) * b.w * b.fit * u])) };
    });
    const need = [new Float64Array(n), new Float64Array(n)]; // how far she has to go to the left, or to the right, at every moment
    const rights = new Float64Array(n * 3); // to the right of the picture along the ground, for the camera may be rolling over; and how much farther she has to go for that
    const gain = new Float64Array(n);
    const grown = new Float64Array(n);
    const seen = new Float64Array(n * 2);
    const lens = new Uint8Array(n);
    for (let i = 0; i < n; i++) {
      const t = s.t + (i - s.pad) / RATE;
      const cam = this.at(t, s);
      const [rx, , rz] = cross3(cam.look, cam.up);
      rights.set([rx, 0, rz], i * 3);
      gain[i] = 1 / Math.max(0.25, rx * rx + rz * rz);
      const [x, y, z, r, leap] = s.she.subarray(i * 5, i * 5 + 5);
      const q = this.seen(cam, [x, y + leap + r, z]);
      const p = (grown[i] = this.grown(t));
      const wide = r * lerp(1, WIDE, p);
      const room = (left, right, weight) => [q[0] - left, right - q[0]].forEach((v, c) => (need[c][i] = Math.max(need[c][i], v * weight)));
      if (q[2] < (keep + 1) * r && q[2] > -2.5 * r) { // where her way leads past the camera she goes past beside the picture, not through the lens
        const out = Math.max(0, q[2]) * tx + 1.5 * r;
        room(-out, out, smooth(keep + 1 - q[2] / r) * smooth(q[2] / r + 2.5));
        lens[i] = 1;
      }
      // The zoom pass can widen the lens for a sidestep. Leave a gutter beyond the words for her outstretched hand.
      seen.set([q[0], q[2] * tx * lerp(0.98, 1.05, p) - wide], i * 2);
      if (q[2] < 0.3) continue;
      for (const b of lines) { // and she steps aside from a line that is being read
        if (t < b.t0 - 0.9 || t > b.read + 0.9) continue;
        const [c, d] = b.ends.map((p) => this.seen(cam, p));
        const far = (c[2] + d[2]) / 2;
        if (Math.min(c[2], d[2]) < 0.3 || (!p && far < q[2])) continue;
        const middle = (c[1] + d[1]) / 2 / far;
        const high = Math.min((q[1] + r * (1 + (TALL - 2) * p)) / q[2], middle + b.half / far) - Math.max((q[1] - r * (1 - 0.2 * p)) / q[2], middle - b.half / far);
        const [x0, x1] = [Math.min(c[0] / c[2], d[0] / d[2]) * q[2], Math.max(c[0] / c[2], d[0] / d[2]) * q[2]];
        // Keep both alternatives for the duration of a line, even when she already clears it on the other side.
        // Otherwise the return from a sidestep takes her straight through the words.
        if (high > 0 && (p || (x0 - wide < q[0] && x1 + wide > q[0]))) {
          room(x0 - wide, x1 + wide, smooth((t - b.t0 + 0.9) / 0.8) * smooth((b.read + 0.9 - t) / 0.8) * smooth(((high * q[2]) / r) * 6));
        }
      }
    }
    // She goes to one side for as long as something is in her way, and early enough: not less because the movement is a soft one.
    const aside = new Float64Array(n * 3);
    for (let a = 0; a < n; a++) if (need[0][a] || need[1][a]) {
      let b = a;
      let [left, right, past] = [0, 0, -1];
      for (let gap = 0; b < n && gap < RATE; b++) {
        gap = need[0][b] || need[1][b] ? 0 : gap + 1;
        left += need[0][b];
        right += need[1][b];
        if (past < 0 && lens[b]) past = b;
      }
      if (past >= 0) [left, right] = [seen[past * 2], 0]; // past the lens on the side on which she is, not first across the picture
      const [side, sign] = left < right ? [need[0], -1] : [need[1], 1];
      for (let i = Math.max(0, a - 9); i < Math.min(n, b + 9); i++) {
        let most = 0;
        for (let k = Math.max(a, i - 9); k <= Math.min(b - 1, i + 9); k++) most = Math.max(most, side[k]);
        for (let c = 0; c < 3; c++) aside[i * 3 + c] = rights[i * 3 + c] * gain[i] * sign * most;
      }
      a = b;
    }
    for (let i = 0; i < n; i++) if (grown[i] && seen[i * 2 + 1] > 0 && !lens.subarray(Math.max(0, i - 15), i + 16).includes(1)) { // but her dance stays in the picture, unless she is just passing the lens
      const x = seen[i * 2] + aside[i * 3] * rights[i * 3] + aside[i * 3 + 1] * rights[i * 3 + 1] + aside[i * 3 + 2] * rights[i * 3 + 2];
      const back = (clamp(x, -seen[i * 2 + 1], seen[i * 2 + 1]) - x) * grown[i];
      for (let c = 0; c < 3; c++) aside[i * 3 + c] += rights[i * 3 + c] * gain[i] * back;
    }
    const soft = eased(aside, 3, 0.14);
    for (let i = 0; i < n; i++) for (let c = 0; c < 3; c++) s.she[i * 5 + c] += soft[i * 3 + c];
    // The camera may be looking up at a gate. Back along the ground until the soles clear the lower edge;
    // the last step through a raised opening is a leap, not a walk through the thing it stands on.
    for (let i = 0; i < n; i++) {
      if (!grown[i]) continue;
      const t = s.t + (i - s.pad) / RATE;
      const cam = this.at(t, s);
      if (cam.up[1] < 0.85) continue;
      const a = i * 5, h = s.she;
      const q = this.seen(cam, [h[a], h[a + 1] + h[a + 4], h[a + 2]]);
      if (q[2] <= 0 || q[1] >= -0.8 * ty * q[2]) continue;
      const length = Math.hypot(cam.look[0], cam.look[2]);
      const forward = (cam.look[0] * cam.up[0] + cam.look[2] * cam.up[2]) / length + 0.8 * ty * length;
      const need = (-0.8 * ty * q[2] - q[1]) * grown[i];
      const gate = s.leave && /into|onto/.test(s.leave.kind) ? smooth((t - s.end + 8) / 3) : 0;
      const back = Math.min(5, need / Math.max(0.1, forward)) * (1 - gate);
      h[a] += cam.look[0] * back / length;
      h[a + 2] += cam.look[2] * back / length;
      h[a + 4] += gate * need / (cam.up[1] + 0.8 * ty * cam.look[1]);
    }
    // Leaving a miniature, the lens withdraws and turns. Stay in its sight until there is room to follow it.
    if (prev?.leave.kind === 'out' && !s.boards.some((b) => b.t0 < s.t + 5)) {
      const { hole } = s.from;
      for (let i = s.pad; i < n; i++) {
        const since = (i - s.pad) / RATE;
        if (since >= 5.5) break;
        const t = s.t + since;
        const power = this.grown(t) * smooth(since / 0.55) * smooth((5.5 - since) / 1.6);
        if (!power) continue;
        const { eye, look } = this.at(t, s);
        const turn = smooth((since - 1.25) / 2.5);
        const r = lerp(0.8 / prev.leave.fit.s, 0.8, turn);
        const far = Math.max(r * 6.6, lerp(0.5, 7.5, turn));
        const k = i * 5;
        const y = lerp(hole.y - r * 1.8, 0, turn);
        s.she[k] = lerp(s.she[k], eye[0] + look[0] * far, power);
        s.she[k + 1] = lerp(s.she[k + 1], Math.max(0, y), power);
        s.she[k + 2] = lerp(s.she[k + 2], eye[2] + look[2] * far, power);
        s.she[k + 3] = lerp(s.she[k + 3], r, power);
      }
    }
    // A sidestep for the next stanza must not pull her away while the microphone is still out.
    const call = this.along;
    if (call?.k === s.k && call.place) {
      const start = Math.max(0, Math.floor((call.from - s.t) * RATE) + s.pad);
      const end = Math.min(n, Math.ceil((call.till + 1.2 - s.t) * RATE) + s.pad);
      for (let i = start; i < end; i++) {
        const t = s.t + (i - s.pad) / RATE;
        const hold = smooth(t - call.from) * smooth((call.till + 1.2 - t) / 1.2);
        for (let c = 0; c < 3; c++) s.she[i * 5 + c] = lerp(s.she[i * 5 + c], call.place.hers[c], hold);
      }
    }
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
    return (s.atmosphere?.kind === 'sun' ? 0 : s.exit * 0.4) + (degrees * Math.PI) / 180;
  }

  /** Puts the forms of a description where they belong: [{name, parts, x, y, z, yaw, size, seed, when}]. Whatever would stand in the way, or in the look
   *  at a line that is sung or at a link, stands elsewhere or not at all. */
  things(s, plan) {
    const out = [];
    const { at, pad } = s;
    const taken = [];
    const n = s.n + pad; // with what the last scene sees of it
    const from = Math.max(0, pad - (s.k && /into|tilt|under/.test(this.scenes[s.k - 1].leave.kind) ? pad * 0.8 : 0));
    const sights = s.boards.map((b) => ({ eyes: [0.02, 0.3, 0.55, 0.8, 1].map((u) => this.read(s, 'at', lerp(b.t0, b.t1, u))), aims: aims(b, 9, 4), x: b.x, z: b.z, far: b.d * 2.4, board: plate(b) }));
    if (s.leave?.at) for (const _ of [0]) sights.push({ eyes: [2.6, 1.8, 1, 0.4].map((u) => this.read(s, 'at', s.end - u)), aims: [[s.leave.at[0], Math.max(0.3, s.leave.at[1]), s.leave.at[2]]], x: s.leave.at[0], z: s.leave.at[2], far: 14 });
    if (s.stand0) sights.push({ eyes: [0.4, 1.2, 2, 2.8].map((u) => this.read(s, 'at', s.t + u)), aims: [[s.stand0.x, (s.from.hole ?? s.from.top).y, s.stand0.z]], x: s.stand0.x, z: s.stand0.z, far: 12 });
    const next = s.leave?.kind === 'lift' ? this.scenes[s.k + 1] : null;
    for (const b of next?.boards ?? []) { // the first lines above all this are read over it, while it is getting small
      if (b.t0 > (s.leave.till ?? next.t + 3)) break;
      const there = (p) => s.leave.fit.point(p);
      const [x, , z] = there([b.x, b.y0, b.z]);
      const eyes = [0.02, 0.25, 0.5, 0.75, 1].map((u) => there(this.read(next, 'at', lerp(b.t0, b.read, u))));
      sights.push({ eyes, aims: aims(b, 9, 4).map(there), x, z, far: Math.max(...eyes.map((e) => Math.hypot(e[0] - x, e[2] - z))) });
    }
    for (let t = s.t + 0.35; t < s.end; t += 0.7) {
      const h = this.read(s, 'she', t, [0, 0, 0, 0, 0], 5);
      const { eye, look, up } = this.at(t, s);
      const right = cross3(look, up);
      const aims = [[h[0], h[1] + h[4] + h[3] * 1.2, h[2]]];
      if (this.grown(t)) for (const side of [-1, 0, 1]) {
        const dx = h[3] * side * 1.6;
        aims.push([h[0] + right[0] * dx, h[1] + h[4] + h[3] * 2.25, h[2] + right[2] * dx]);
      }
      sights.push({ eyes: [eye], aims, x: h[0], z: h[2], far: 16 });
    }
    sights.push(...singalong.sights(this, s));
    const hosts = s.boards.flatMap((b) => b.stones);
    const free = (item, r, { gap = 0.4, crowd = true, over = false } = {}) => {
      if (this.stopped(s, item.x, item.z, r)) return false;
      if (crowd && taken.some((o) => Math.hypot(o.x - item.x, o.z - item.z) < o.r + r * 0.8 + gap)) return false;
      const [all, hiding] = [false, true].map((soft) => boxes(item, plan.matters, soft));
      for (const b of [...all, ...hiding]) [b.hx, b.hy, b.hz] = [b.hx + 0.12, b.hy + 0.12, b.hz + 0.12];
      const low = Math.min(...all.map((b) => b.y - reachY(b)));
      for (let i = from; i < n; i += 5) {
        const [dx, dy, dz] = [at[i * 3] - item.x, at[i * 3 + 1], at[i * 3 + 2] - item.z];
        if (Math.abs(dx) > r + 3 || Math.abs(dz) > r + 3 || (over && low > dy + 0.7)) continue;
        for (const b of all) if (b.y - reachY(b) < dy + 0.6 && b.y + reachY(b) > dy - 1.2 && near(b, at[i * 3], at[i * 3 + 2]) < CLEAR) return false;
      }
      for (const q of all) if (hosts.some((h) => near(q, h.x, h.z) < 0.3 && q.y - reachY(q) < h.y + reachY(h))) return false;
      for (const { eyes, aims: list, x, z, far, board } of sights) {
        if (Math.hypot(x - item.x, z - item.z) > far + r + 8) continue;
        for (const q of hiding) for (const e of eyes) if ((board && inFront(q, e, board)) || list.some((p) => blocks(q, e, p))) return false;
      }
      return true;
    };
    const stand = (name, x, z, yaw, when, { size = 1, id = 0, moves = null, sure = false, level = false, ...how } = {}) => { // `level`: at height 0, for a link counts on it
      const form = plan.forms[name];
      if (!form) return false;
      const item = { name, parts: form.parts, x, z, yaw, size, moves, seed: (this.seed ^ Math.imul(id + s.k * 1000 + 1, 2654435761)) >>> 8, when, y: level ? 0 : LYING * (1 + Object.keys(plan.forms).indexOf(name)) + (how.over ? 0 : this.ground(s, x, z, plan.ground.relief) - (plan.ground.relief ? 0.1 : 0)) }; // no two flat things lie at the same height
      const wide = form.r * size;
      if (sure && form.parts.length > 7) { // of what is repeated in it, the piece that stands before a line is left out
        const many = (p) => form.parts.filter((o) => o.kind === p.kind && Math.abs(o.h - p.h) < 0.1).length > 3;
        const kept = form.parts.filter((p) => !many(p) || !boxes({ ...item, parts: [p] }, plan.matters, true).some((q) => sights.some((g) => g.eyes.some((e) => g.aims.some((a) => blocks(q, e, a))))));
        if (kept.length >= form.parts.length * 0.6) item.parts = kept;
      }
      if (!sure && !free(item, wide, how)) return false;
      if (how.crowd !== false) taken.push({ x, z, r: wide * 0.8 });
      out.push(item);
      return true;
    };
    let id = 0;
    if (s.stand && s.thing) stand(s.thing, s.stand.x, s.stand.z, s.stand.yaw, s.end, { sure: true, level: true, id: id++ });
    if (s.stand0 && s.from.thing) stand(s.from.thing, s.stand0.x, s.stand0.z, s.stand0.yaw, s.t, { sure: true, level: true, id: id++ });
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
      const { size, how } = set;
      const deed = /toppling|rising|growing|shrinking|turning/.test(set.moves) && s.deeds?.find((d) => !set.at || d.n === set.at); // she sets it going, if she is there
      const at = deed ? deed.t + 0.35 : set.at && this.lines.find((l) => l.n === set.at)?.t;
      let n = 0;
      const go = () => (set.moves ? { kind: set.moves, from: at || /toppling|rising|growing|shrinking/.test(set.moves) ? (at || lerp(s.t, s.end, 0.4)) + (n++) * 0.32 : undefined } : null); // one after the other
      const r = form.r * size;
      if (how === 'one') {
        if (s.hero && set.form === s.hero.name) stand(set.form, s.hero.x, s.hero.z, s.hero.yaw, time(0.5), { size: s.hero.size, id: id++, moves: go(), sure: true });
        continue;
      }
      if (how === 'ring') {
        const R = clamp(set.off || r + 9, r + (s.heartRoom ?? 3) + 0.6, 40);
        const m = clamp(Math.round((TAU * R) / Math.max(r * 2.1, set.every || r * 3)), 3, 36);
        for (let k = 0; k < m; k++) {
          const a = (k / m) * TAU + chance(this.seed, 12, s.k);
          stand(set.form, s.heart[0] + Math.cos(a) * R, s.heart[1] + Math.sin(a) * R, -Math.PI / 2 - a, time(0.5), { size, id: id++, moves: go() });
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
        if (how === 'over') stand(set.form, x, z, yaw, when, { size, id, over: true, crowd: false, moves: go() });
        else if (how === 'scatter' || how === 'far') {
          const side = chance(this.seed, id + s.k * 99, 31) < 0.5 ? -1 : 1;
          const off = how === 'far' ? Math.max(24, set.off) + 26 * chance(this.seed, id, 32) : r + 2.2 + (base + 13) * chance(this.seed, id + s.k * 99, 32) ** 1.6;
          stand(set.form, x + rx * off * side, z + rz * off * side, how === 'far' ? yaw - (side * Math.PI) / 2 : chance(this.seed, id, 33) * TAU, when, { size: size * lerp(0.75, 1.3, chance(this.seed, id, 34)), id, moves: go() });
        } else for (const side of how === 'left' ? [-1] : how === 'right' ? [1] : [-1, 1]) for (const more of [0, 1.2, 2.8, 5]) // further out where it would stand in a look
          if (stand(set.form, x + rx * (base + more) * side, z + rz * (base + more) * side, yaw - (side * Math.PI) / 2, when, { size, id: id * 3 + side + 1, gap: 0.05, moves: go() })) break;
        id++;
      }
    }
    return this.composed(s, out, plan, (name, x, z, yaw, t) => stand(name, x, z, yaw, t, { id: id++, gap: 0.05 }), sets);
  }

  /** Whether a thing stands before a line while it is read. */
  hides(s, item, matters) {
    const list = boxes(item, matters, true);
    return s.boards.some((b) => {
      const [board, points] = [plate(b), aims(b, 9, 4)];
      return [0.02, 0.25, 0.5, 0.75, 1].some((u) => {
        const e = this.read(s, 'at', lerp(b.t0, b.read, u));
        return list.some((q) => inFront(q, e, board) || points.some((p) => blocks(q, e, p)));
      });
    });
  }

  /** Looks at the scene second by second as the camera will: whatever fills the picture from near by goes, and where there is nothing to be seen something
   *  is put, as far away as it looks well. */
  composed(s, out, plan, stand, sets) {
    const { tx, ty } = this.lens;
    const sure = new Set([s.thing && s.stand ? out[0] : null, ...out.filter((it) => it.name === s.hero?.name || it.name === s.from?.thing)]);
    const stones = new Map(out.map((it) => [it, boxes(it, plan.matters)]));
    const hosts = s.boards.flatMap((b) => b.stones);
    const more = sets.filter((q) => /both|left|right|ring|scatter|far/.test(q.how)).map((q) => q.form).filter((f, k, all) => all.indexOf(f) === k);
    const tilted = this.scenes[s.k - 1]?.leave.kind === 'tilt';
    let quiet = -Infinity;
    for (let t = s.t + (tilted ? -3 : 1); t < s.end - 0.8; t += 1) {
      const { eye, look, up } = this.at(t, s);
      const r = cross3(look, up);
      const near = new Map();
      let [full, all] = [0, 0];
      for (let i = -3; i <= 3; i++) for (let j = -2; j <= 2; j++) {
        const d = [0, 1, 2].map((c) => look[c] + (r[c] * tx * i) / 3.3 + (up[c] * ty * j) / 2.4);
        all++;
        let [least, first] = [50, null];
        for (const [it, list] of stones) {
          if (Math.hypot(it.x - eye[0], it.z - eye[2]) > 60) continue;
          for (const q of list) {
            const at = meets(q, ...eye, ...d);
            if (at < least) [least, first] = [at, it];
          }
        }
        for (const q of hosts) if (meets(q, ...eye, ...d) < least) [least, first] = [0, 'host'];
        if (first) full++;
        if (first && least < 5.5) near.set(first, (near.get(first) ?? 0) + 1);
      }
      for (const [it, n] of near) if (it !== 'host' && !sure.has(it) && n > all * 0.42) {
        stones.delete(it);
        out.splice(out.indexOf(it), 1);
      }
      if (full > all * 0.1 || t < quiet || !more.length) continue;
      if (Math.abs(look[1]) > 0.6) { // it looks at what will be the ground: there something stands out from it
        if (look[1] > 0) continue;
        const c = [0, 2].map((q) => eye[q] - (look[q] * eye[1]) / look[1]);
        for (const [i, j] of [[0.3, 0.5], [0.3, -0.5], [-0.4, 0.4], [-0.4, -0.4], [0.7, 0.2], [0.7, -0.2]]) {
          const form = plan.forms[more[Math.abs(Math.round(i * 10 + j * 30)) % more.length]];
          const d = eye[1] * tx;
          if (stand(Object.keys(plan.forms).find((n) => plan.forms[n] === form), c[0] + i * d * 1.4 + form.r, c[1] + j * d * 1.6, chance(this.seed, Math.round(i * 90), Math.round(j * 90)) * TAU, t)) stones.set(out.at(-1), boxes(out.at(-1), plan.matters));
        }
        quiet = t + 4;
        continue;
      }
      const a = Math.atan2(look[2], look[0]);
      search: for (const far of [1, 1.4, 1.9]) for (const side of chance(this.seed, Math.round(t)) < 0.5 ? [0.4, -0.4, 0.1] : [-0.4, 0.4, -0.1]) for (const name of [...more.slice(Math.round(t) % more.length), ...more]) {
        const form = plan.forms[name];
        const d = clamp(Math.max(form.high * 1.3, form.r * 2), 7, 26) * far;
        const b = a + Math.atan(tx * side);
        const [x, z] = [eye[0] + Math.cos(b) * d, eye[2] + Math.sin(b) * d];
        if (s.small && Math.hypot(x - s.middle[0], z - s.middle[1]) > s.round - form.r - 0.6) continue;
        if (!stand(name, x, z, Math.PI / 2 - Math.atan2(-Math.sin(b), -Math.cos(b)), t)) continue;
        stones.set(out.at(-1), boxes(out.at(-1), plan.matters));
        quiet = t + 1.5;
        break search;
      }
    }
    return out;
  }

  /** The heights of the ground of a scene, and how far it goes. */
  relief(s, relief) {
    const { small } = s;
    const step = small ? 0.8 : 1.25;
    const reach = 44;
    const [cx, cz] = s.middle;
    const before = this.scenes[s.k - 1]?.link;
    const xs = s.points.map((p) => p[0]);
    const zs = s.points.map((p) => p[1]);
    const [x0, z0] = [Math.floor((Math.min(...xs) - reach) / step) * step, Math.floor((Math.min(...zs) - reach) / step) * step];
    const [nx, nz] = [Math.ceil((Math.max(...xs) + reach - x0) / step) + 1, Math.ceil((Math.max(...zs) + reach - z0) / step) + 1];
    const near = new Uint8Array(nx * nz);
    const heights = new Float32Array(nx * nz);
    const wall = s.leave?.kind === 'tilt' ? s.leave.at : null;
    const f = level(s.exit);
    for (let j = 0; j < nz; j++) for (let i = 0; i < nx; i++) {
      const [x, z] = [x0 + i * step, z0 + j * step];
      const k = j * nx + i;
      if (small ? Math.hypot(x - cx, z - cz) > small + step * 0.5 : this.away(s, x, z) > reach) continue;
      if (before === 'tilt' && x < -step) continue;
      if (wall && (x - wall[0]) * f[0] + (z - wall[2]) * f[2] > step) continue;
      near[k] = 1;
      if (relief && !wall && before !== 'tilt') heights[k] = this.ground(s, x, z, relief);
    }
    return { heights, near, x0, z0, step, nx, nz };
  }
}

/** A direction, turned towards another by so much at most. */
export function toward(a, b, most) {
  const d = clamp(a[0] * b[0] + a[1] * b[1] + a[2] * b[2], -1, 1);
  const all = Math.acos(d);
  if (all <= most) return b;
  if (Math.abs(a[1]) < 0.9 && Math.abs(b[1]) < 0.9) { // along the horizon and up or down at the same time, as a head turns; the shortest way would lead over the top
    const [h, e] = [Math.atan2(a[2], a[0]), Math.asin(a[1])];
    const [dh, de] = [turned(Math.atan2(b[2], b[0]) - h), Math.asin(b[1]) - e];
    const k = Math.min(1, most / Math.hypot(dh * Math.cos(e + de / 2), de));
    return [Math.cos(e + de * k) * Math.cos(h + dh * k), Math.sin(e + de * k), Math.cos(e + de * k) * Math.sin(h + dh * k)];
  }
  let side = b.map((v, c) => v - a[c] * d);
  if (Math.hypot(...side) < 0.05) side = [-a[2], 0, a[0]]; // straight behind: over the right shoulder
  side = unit(side);
  return unit(a.map((v, c) => v * Math.cos(most) + side[c] * Math.sin(most)));
}
const ORDER = ['one', 'ring', 'over', 'both', 'left', 'right', 'scatter', 'far'];
/** A line as the words by which it can be broken: as phrases() in type_direction.py. */
const phrases = (text) => text.replace(/(?<=[\u3041-\u309f])(?=[\u30a1-\u30fa\u4e00-\u9fff])/g, ' ').replace(/\S{13,}/g, (m) => m.replace(/((?:[^-]+-){2})(?=[^-]+-)/g, '$1 '));
/** How large the words of a line get in a room of w by h: [width, height, height of a letter] of the block with the rows that make the letters largest. */
function block(l, w, h) {
  const text = phrases(l.text);
  const wide = [...text].reduce((a, c) => a + (c === ' ' ? 0.3 : /[\u1100-\uffdc]/.test(c) ? 0.92 : 0.52), 0) * 1.12; // in heights of a letter; one word is set larger
  let best = [0, w, h];
  for (let rows = 1; rows <= Math.min(5, text.split(' ').length); rows++) {
    const row = wide / rows + (rows > 1 ? 1.1 : 0); // rows are never all of a length
    const em = Math.min(w / row, h / (rows * 1.2));
    if (em > best[0]) best = [em, em * row, em * rows * 1.2];
  }
  return [best[1], best[2], best[0]];
}
const HOST = { board: { glow: 0 } };
const column = (x, z, r, h) => ({ x, y: h / 2, z, ax: [1, 0, 0], ay: UP, az: [0, 0, 1], hx: r * 0.85, hy: h / 2, hz: r * 0.85, m: HOST.board });
const reachY = (b) => Math.abs(b.ax[1]) * b.hx + Math.abs(b.ay[1]) * b.hy + Math.abs(b.az[1]) * b.hz;
const blocks = (q, e, p) => meets(q, ...e, p[0] - e[0], p[1] - e[1], p[2] - e[2]) < 0.985;
/** Whether something, seen from `e`, stands before a board, however small it is: its middle is on this side of it. */
const inFront = (q, e, board) => {
  const at = meets(board, ...e, q.x - e[0], q.y - e[1], q.z - e[2]);
  return at > 1 && at < 50;
};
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
    const at = [b.x - Math.sin(b.facing) * b.w * i, b.y0 + b.h * j, b.z + Math.cos(b.facing) * b.w * i];
    const e = b.on === 'road' && b.scatter?.eye; // it lies on the ground behind the place where it seems to stand
    out.push(e ? e.map((v, c) => v + ((at[c] - v) * (e[1] - 0.1)) / (e[1] - at[1])) : at);
  }
  return out;
}
/** A stanza that has been read is gone before another stands in the same part of the picture. */
function giveWay(b, o) {
  const till = Math.min(b.mates[0].till, Math.max(b.read + 0.12, Math.min(o.t0 - 0.1, o.mates[0].shown + 0.2)));
  for (const q of b.mates) q.till = till;
  const shown = Math.max(o.mates[0].shown, Math.min(o.t0 - 0.1, till - 0.1));
  for (const q of o.mates) q.shown = shown;
}
/** A board as a box. */
const plate = (b) => ({ x: b.x, y: b.y0 + b.h / 2, z: b.z, ax: [Math.sin(b.facing), 0, -Math.cos(b.facing)], ay: UP, az: [Math.cos(b.facing), 0, Math.sin(b.facing)], hx: b.w / 2, hy: b.h / 2, hz: 0.2 });
const ends = (b) => [-0.5, 0.5].map((i) => [b.x - Math.sin(b.facing) * b.w * i, b.z + Math.cos(b.facing) * b.w * i]);
/** The other places that are tried for a stanza, the least change first: how much farther from the camera, how far round it, how much higher and how large. */
const PLACES = [1, 0.8, 1.25, 0.65, 1.55].flatMap((far) => [0, 0.12, -0.12, 0.26, -0.26, 0.45, -0.45, 0.7, -0.7, 1, -1].flatMap((round) => [0, 0.9, 2, 3.6].flatMap((up) => [1, 0.8, 0.62, 1.25, 1.6].map((size) => ({ far, round, up, size,
  cost: 0.8 * Math.abs(Math.log(far)) + 0.9 * Math.abs(round) + 0.22 * up + 2 * Math.abs(Math.log(size)) }))))).filter((m) => m.cost > 0).sort((a, b) => a.cost - b.cost);
const BADLY = 0.006; // of a stanza, from here on another place is looked for
const WORSE = 60; // what it costs when nothing of a stanza can be read
/** The boards of a stanza at another place, as seen from `e`. In the air they hang; what was a wall, a pillar or a road is none there. */
function displaced(v, e, { far, round, up, size }) {
  const [dx, dz, c, n] = [(v.x - e[0]) * far, (v.z - e[2]) * far, Math.cos(round), Math.sin(round)];
  const on = up || (v.on === 'hang') ? 'hang' : /road|scatter|shadow/.test(v.on) ? 'stand' : v.on;
  const foot = v.whole.y0 + up;
  return v.mates.map((b) => ({ ...b, scatter: undefined, on, x: e[0] + dx * c - dz * n, z: e[2] + dx * n + dz * c, facing: b.facing + round, w: b.w * size, h: b.h * size, em: b.em * size, y0: foot + (b.y0 - v.whole.y0) * size,
    whole: { w: v.whole.w * size, h: v.whole.h * size, y0: foot }, curve: on === 'wrap' ? b.curve / size : 0 }));
}
/** Where the camera at `e` looks when a line is sung: a little along with the voice. */
function aimed(o, t, e) {
  if (o.look) return unit(o.look.map((v, c) => v - e[c])); // the picture is composed around more than the line
  const slide = (clamp((t - o.t0) / (o.t1 - o.t0), 0, 1) - 0.5) * 0.14 * o.w;
  const x = o.x + Math.sin(o.facing) * slide - e[0], z = o.z - Math.cos(o.facing) * slide - e[2];
  const pan = o.pan ?? 0;
  return unit([x - z * pan, (o.on === 'road' ? 0.2 * o.h : lerp(o.whole.y0 + o.whole.h * 0.5, o.y0 + o.h * 0.5, 0.45)) - e[1], z + x * pan]);
}
/** Whether something solid goes through a board. */
function cutBy(b, stones) {
  const points = [-0.5, -0.25, 0, 0.25, 0.5].map((i) => [b.x - Math.sin(b.facing) * b.w * i, b.z + Math.cos(b.facing) * b.w * i]);
  return stones.some((q) => q.y - q.hy < b.y0 + b.h && q.y + q.hy > b.y0 + 0.1 && points.some(([x, z]) => near(q, x, z) < 0.35));
}
/** Whether two boards go through each other, seen from above. */
function crossed(a, b) {
  const [[p, q], [r, s]] = [ends(a), ends(b)];
  const side = (u, v, w) => (v[0] - u[0]) * (w[1] - u[1]) - (v[1] - u[1]) * (w[0] - u[0]);
  return side(p, q, r) * side(p, q, s) < 0 && side(r, s, p) * side(r, s, q) < 0;
}
