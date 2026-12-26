// The one take of a song: where the camera is at every moment from the first bar to the last, where the words stand, where Velody is, and where
// the things of every scene are. All of it is worked out ahead, as tables over the song's time; whoever asks for a moment gets it, whether the
// song came there by itself, was wound there, or the page has just been opened. This file knows no page and no graphics card.
//
// The take is a chain of scenes. Each has a measure and a "down" of its own: the next scene lies inside, around, on, under or on the wall of a
// thing of the one before, so a link is no cut and no trick but a place the camera goes through. What a scene is to its neighbour is one matrix
// (size, turn, shift). The tables of a scene reach over its ends with what its neighbours do, in its own measure; smoothing them is linear, so
// both sides of a link get the very same camera.
import { boxes, build, chance, hills, KINDS, meets, Mesh, STRIDE, SURFACES } from './forms.js';
import * as blocking from './blocking.js';
import { stageFlight } from './encore.js';
import { crossing } from './obstacles.js';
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
const { WIDE, TALL } = blocking;
const LEAST = 26; // css px: no letter of a line is smaller while it is sung
const SOON = 0.8; // s: a line that begins so soon after a link is looked at from before it
const LYING = 0.003; // m that a scene lies above the thing on which it lies, so that one can tell which of the two is on top
const CLIMB = 6; // m: how high a thing is at most onto which the camera goes, or from which it comes
const MOVES = {
  walk: [EYE, EYE, 0.35, 1], glide: [1.9, 2.2, 0.6, 1.1], low: [0.7, 0.85, 0.4, 0.9], rise: [1.6, 2.9, 0.7, 1], sink: [3, 1.7, 0.6, 1], high: [2.7, 2.9, 0.5, 1.1], fly: [2.2, 2.9, 0.8, 1.35], push: [1.8, 1.6, 0.05, 0.75],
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
    scenes.push({ ...s, t: i ? s.t : 0, set: own.set ?? s.set ?? [], link: s.link ?? 'into', hole: thing?.hole ?? HOLE, top: thing?.top ?? TOP, own,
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
    this.lens = lens(screen.w, screen.h);
    this.rate = RATE;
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
    for (const s of this.scenes.slice(kept.length)) s.shots = blocking.shots(this, s);
    for (const s of this.scenes.slice(kept.length)) this.travel(s);
    for (const s of this.scenes.slice(from)) this.place(s);
    for (const s of this.scenes.slice(kept.length)) blocking.marks(this, s);
    this.goes(from);
    for (const s of this.scenes.slice(kept.length)) this.great(s);
    for (const s of this.scenes.slice(kept.length)) this.words(s);
    if (this.along?.k >= kept.length) this.goes(from); // now it is known where she calls him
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
    for (const s of this.scenes.slice(from)) this.track(s);
    for (const s of this.scenes.slice(from)) this.known(s);
    for (const s of this.scenes.slice(from)) this.crosses(s);
    for (const s of this.scenes.slice(from)) stageFlight(this, s, RATE);
  }

  /** Her way through the scenes from one on: see blocking.js. */
  goes(from) {
    for (const s of this.scenes.slice(from)) blocking.path(this, s);
    for (const s of this.scenes.slice(from)) s.she = eased(this.reach(s, 'hers', 5), 5, 0.28);
    for (const s of this.scenes.slice(from)) crossing(this, s);
  }

  /** Where she is at a moment, in the measure of a scene: [x, y, z, r, leap]. */
  hers(s, t) {
    return this.read(s, 'she', t, [0, 0, 0, 0, 0], 5);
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
    const scenes = this.scenes.map(({ raw, see, top3, hers, points, heroStones, solid, ...s }) => ({ ...s, boards: s.boards.map(({ stones, ...b }) => b) }));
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
    return lerp(1.15, 1.7, s.energy) * (MOVES[s.move]?.[3] ?? 1);
  }

  /** The line on the ground, a quarter of a metre from point to point. Every scene begins at 0 0 and goes along x. */
  route(s, was) {
    const r = (n) => chance(this.seed, s.k * 7 + n, 77);
    const [, , bend] = MOVES[s.move] ?? MOVES.glide;
    s.v = this.speed(s);
    s.side = was?.side ?? (r(1) < 0.5 ? 1 : -1); // the way turns to this side; what matters most stands there
    if (was) Object.assign(s, { points: was.points, long: was.long, exit: was.exit, retreat: was.retreat });
    else {
      // Out of a small world the camera withdraws, goes aside and passes the thing out of which it has come: it never has to look the other way.
      const back = /out|lift/.test(this.scenes[s.k - 1]?.link) && { far: this.scenes[s.k - 1].link === 'out' ? 4.4 : 3.6, round: clamp((s.from.room + 2.6) / 2, 2.2, 3.6) };
      const spent = back ? back.far + Math.PI * back.round : 0;
      const long = Math.max(5 + spent, s.v * (s.end - s.t - singalong.idle(this, s)) * (s.link && s.k < this.scenes.length - 1 ? 0.8 : 0.95));
      const open = bend * s.side * lerp(0.75, 1.25, r(2)) * clamp((long - spent) / 24, 0.45, s.move === 'orbit' ? 1.6 : 1.25);
      const n = Math.ceil(long / 0.25);
      const points = [[0, 0]];
      for (let k = 0; k < n; k++) {
        const g = ((k + 0.5) / n) * long;
        const u = Math.max(0, (g - spent) / (long - spent));
        const a = (back ? s.side * clamp((g - back.far) / back.round, 0, Math.PI) - 1.4 * open * (u - Math.sin(u * TAU) / TAU) : open * (u - Math.sin(u * TAU) / TAU));
        points.push([points[k][0] + (Math.cos(a) * long) / n, points[k][1] + (Math.sin(a) * long) / n]);
      }
      s.points = points;
      s.long = long;
      s.exit = back ? s.side * Math.PI - 1.4 * open : open;
      s.retreat = back && [back.far, spent];
    }
    const { points, long } = s;
    const open = s.exit - (s.retreat ? s.side * Math.PI : 0);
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
      v[i - i0] = (1 - (0.04 + 0.09 * s.energy) * Math.cos(u * TAU)) * lerp(0.5, 2, blocking.going(s, t)) * singalong.pace(this, s, t);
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
      raw.set([lerp(p[0], q[0], at - k), lerp(lerp(y0, y1, smooth(u)), lead, settle) + lerp(0.25, 0.8, s.energy) * (1 - settle) * blocking.going(s, from + i * dt), lerp(p[1], q[1], at - k)], i * 3); // it swings up over the way from mark to mark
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
    const start = s.t + PAD, end = Math.min(this.duration, s.end - PAD);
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
    if (key === 'she') out[4] = Math.max(0, out[4]); // no negative leap between landing and the next row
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

  /** The direction in which the camera looks when nothing else draws it: at her. */
  ahead(s, t) {
    const [e, h] = [this.read(s, 'at', t), this.hers(s, t)];
    return Math.atan2(h[2] - e[2], h[0] - e[0]);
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
    const hers = this.trail(s);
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
        if (this.meets(hers, all, x, z, r)) continue;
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

  /** Where she passes in a scene, five times a second: [x, y, z, r]. What is put there later leaves her this way. */
  trail(s) {
    const out = [];
    for (let i = s.k ? 0 : s.pad; i < s.n + s.pad; i += 6) {
      const [x, y, z, r, leap] = s.she.subarray(i * 5, i * 5 + 5);
      out.push([x, y + leap, z, r]);
    }
    return out;
  }

  /** Whether she would meet any of these boxes, that lie within `r` of x, z. Her arms swing over what is no higher than her knees, and she leaps over it when it is
   *  short; through what is low and wide she would wade. */
  meets(trail, stones, x, z, r) {
    return trail.some(([a, y, c, R]) => Math.abs(a - x) < r + 2 && Math.abs(c - z) < r + 2 && stones.some((b) => {
      const top = b.y + reachY(b) - y;
      return b.y - reachY(b) < y + TALL * R && top > 0.25 * R && (top > R || Math.max(b.hx, b.hz) > 1.2 * R) && near(b, a, c) < (top > R ? 2.2 : 0.8) * R;
    }));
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
    if (s.crossing) solid.push(...boxes(s.crossing.item, s.own.matters));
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
    const hers = [t0, (t0 + t1) / 2, t1].map((t, i) => { // where she is meanwhile, as directions and slopes from the camera
      const [e, [x, y, z, r, leap]] = [[A, M, B][i], this.hers(s, t)];
      const d = Math.max(1.2, Math.hypot(x - e[0], z - e[2]));
      return { a: Math.atan2(z - e[2], x - e[0]), d, half: Math.atan((WIDE * r) / d), foot: (y - e[1]) / d, head: (y + leap + TALL * r - e[1]) / d };
    });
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
    const share = Math.min(0.94, (tall ? 0.94 : long > 22 ? 0.9 : 0.76) * largest);
    const before = this.scenes[s.k - 1]?.leave;
    const door = before?.kind === 'into' && t0 < s.t + SOON ? before : null; // it is read through the opening already
    const leaving = s.leave && lines.at(-1).n === s.lines.at(-1).n && s.end - t1 < 2.4 + (EARLY[s.leave.kind] ?? 0) ? s.leave : null; // the last one stands where the way goes on
    const goal = leaving && !/out|lift/.test(leaving.kind) ? Math.atan2(leaving.at[2] - M[2], leaving.at[0] - M[0]) : s.exit; // where the camera has to look in the end
    const eye = (A[1] + B[1]) / 2;
    const over = leaving && /into|onto/.test(leaving.kind) ? Math.min(4, (s.thingHigh ?? 0) + 0.2) : s.retreat && t0 < s.shots[0].till ? Math.min(CLIMB, s.from.high + 0.2) : 0; // above the thing through which one leaves, or out of which one has come
    const above = /stand|hang/.test(mode) ? [0, ...(over > 0 ? [over] : []), ...(s.heartHigh < CLIMB ? [s.heartHigh + 0.2] : [])] : [0]; // or over whatever would hide it
    const foot = (h) => (mode === 'hang' ? Math.max(1.1, eye - h * 0.1) : mode === 'float' ? 0.22 : /wall|shadow/.test(mode) ? Math.max(0.6, eye - h * 0.42) : mode === 'road' ? 0.1 : Math.max(0.1, eye - h * 0.6));
    const own = lines.map((q) => { // from where each of them is read
      const { t0: a, read: b } = this.time(q);
      return [at(a), at(b)];
    });
    const point = this.screen.h / 2 / ty; // css px of what is one m large and one m away
    const tries = [];
    const middle = hers[1].a;
    const turns = (door ? [0, 0.12, 0.25] : tall ? [0, 0.05, 0.1, 0.17] : [0, 0.08, 0.17, 0.28, 0.4]).flatMap((v) => (v ? [middle - v, middle + v] : [middle]));
    const trail = this.trail(s);
    for (const a of turns) for (const near of [1.4, 3, 5, 8].map((v) => hers[2].d + v)) for (const twist of /wall|shadow/.test(mode) ? [0.2, 0.42, 0.6] : [0, 0.2, 0.38]) for (const large of [1, 0.74, 0.55]) for (const up of [...above, -1]) {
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
      const far = [dA, Math.hypot(x - M[0], z - M[2]), dB];
      const over = up < 0 ? Math.max(...hers.map((o, i) => [A, M, B][i][1] + far[i] * o.head)) + 0.08 * close : up; // the words stand above her head
      const y0 = Math.max(over, foot(h));
      let score = (large - 1) * 6 - (y0 > 0.45 ? 0.3 : 0) + 4 * Math.min(1, dB / dA, dA / dB) + 0.8 * least - 0.6 * Math.abs(turned(aA - looked)) - 8 * Math.max(0, Math.abs(turned(aA - looked)) - able - 0.12) - 0.5 * Math.abs(turned(aB - aA)) - 0.3 * Math.abs(turned(aB - this.ahead(s, t1))) - (leaving ? 0.8 * Math.abs(turned(aB - goal)) : 0) - 13 * Math.max(0, Math.abs(turned(aB - goal)) - left) + 0.35 * chance(this.seed, l.n * 8 + side, Math.round(near * 4 + a * 50));
      score -= 4 * Math.max(0, ...parts.map((q, i) => 1 - (q[2] * point) / Math.max(...away[i]) / LEAST));
      hers.forEach((o, i) => { // she and the words in one picture, and neither before the other
        const [e, d] = [[A, M, B][i], far[i]];
        const off = turned(Math.atan2(z - e[2], x - e[0]) - o.a);
        const half = Math.atan((w / 2 / d) * Math.max(0.5, slant(e)));
        const [low, high] = [(y0 - e[1]) / d, (y0 + h - e[1]) / d];
        const [ox, oy] = [Math.min(off + half, o.half) - Math.max(off - half, -o.half), Math.min(high, o.head) - Math.max(low, o.foot)];
        if (ox > 0 && oy > 0) score -= 1 + (9 * ox * oy) / (2 * half * (high - low));
        score -= 7 * Math.max(0, (Math.max(off + half, o.half) - Math.min(off - half, -o.half)) / (2 * Math.atan(tx) * 0.95) - 1) + 16 * Math.max(0, (Math.max(high, o.head) - Math.min(low, o.foot)) / (2 * ty * 0.8) - 1);
      });
      const me = { x, z, w, h, parts, facing, large, y0, t0, t1, n: l.n, verse: l.n, on: mode === 'stand' && y0 > 0.45 ? 'hang' : mode, curve: 1 / (w * 0.52) };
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
      const stones = /stand|hang/.test(me.on) ? [] : this.host(me).flatMap((it) => boxes(it, HOST));
      if (stones.length && (s.boards.some((o) => cutBy(o, stones)) || this.meets(trail, stones, me.x, me.z, me.w))) score -= 9; // nor through any other, nor on her way
      if (stones.length) for (const o of past) for (const u of [0, 0.5, 1]) { // nor before it
        const e = at(lerp(o.t0, o.t1, u));
        for (const p of aims(o)) if (stones.some((q) => blocks(q, e, p))) score -= 0.8;
      }
      if (leaving?.at && leaving.kind !== 'out') { // and not before the thing of the link
        const p = [leaving.at[0], Math.max(0.5, leaving.at[1]), leaving.at[2]];
        for (const u of [0.2, 0.9]) if (blocks(plate(me), at(lerp(t1, s.end, u)), p)) score -= 2;
      }
      if (!best || score > best.score) best = { score, on: me.on, x: me.x, y0: me.y0, z: me.z, w: me.w, h: me.h, large: me.large, parts: me.parts, facing: me.facing, side, d };
    }
    best ??= { score: -9, y0: foot(7 * ty), x: M[0] + Math.cos(middle) * 10, z: M[2] + Math.sin(middle) * 10, w: 18 * tx * share, h: 7 * ty, parts: lines.map((q) => block(q, 18 * tx * share, (7 * ty) / lines.length)), facing: middle + Math.PI, side: 1, d: 9 };
    if (mode === 'road' && best.h > eye * 0.78) {
      best.parts = best.parts.map(([w, h, em]) => [w, (h * eye * 0.78) / best.h, (em * eye * 0.78) / best.h]);
      best.h = eye * 0.78;
    }
    const { y0 } = best;
    const b = { n: l.n, verse: l.n, t0, t1, read: till, on: mode, ...best, curve: mode === 'wrap' ? 1 / (best.w * 0.52) : 0 };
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
      if (b.y0 < s.at[i * 3 + 1] + 0.5 && Math.abs(dx * ux + dz * uz) < half && (Math.abs(side) < 0.7 || (last !== null && last * side < 0))) return true;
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
      const her = this.hers(s, t);
      const next = all.find((x) => x.t0 > t)?.t0 ?? Infinity;
      const last = all.findLast((x) => x.t1 <= t)?.t1 ?? -Infinity;
      const rests = s.heartRoom && (t > last + 0.4 || !all.length) && t < next - 0.8; // nobody sings: the great thing of the scene draws the look
      let look = s.retreat && t < Math.min(s.shots[0].till, next - 0.4) ? shown(e, her, this.lens, before.kind === 'out' ? [0, s.from.hole.y, 0] : [s.stand0.x, s.from.top.y, s.stand0.z], 1) : shown(e, her, this.lens, s.heartRoom && [s.heart[0], s.heartHigh, s.heart[1]], rests ? 1 : 0);
      let up = UP;
      const o = all[b];
      if (o?.far && /into|onto/.test(after.kind) && t > o.t0 - 1) { // the first line of the next scene, seen from here
        look = after.fit.turn(aimed(o, t, after.fit.back(e), this.within(her, after.fit), this.lens));
      } else if (o && !o.far && t < (o.along ? this.along.hold[1] : o === boards.at(-1) && EARLY[after?.kind] ? o.read : o.t1 + 0.2)) {
        look = aimed(o, t, e, her, this.lens);
      } else if (after && t > s.end - (EARLY[after.kind] ? 4 : 2.4)) {
        if (after.kind === 'into' || after.kind === 'onto') {
          const p = after.kind === 'into' ? after.at.map((v, c) => v + after.into[c] * after.w * 2) : after.fit.point([5, 0.9, 0]);
          look = unit(p.map((v, c) => v - e[c]));
        } else if (after.kind === 'out') look = f;
        else if (after.kind === 'lift' && t >= (this.scenes[s.k + 1].lines?.[0]?.t ?? Infinity) - 1.3) look = f; // up again when there is something to read; until then it looks down at her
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

  /** She in the measure of the scene that a fit leads to. */
  within([x, y, z, r, leap], fit) {
    return [...fit.back([x, y, z]), r / fit.s, leap / fit.s];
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
      for (let t = b.t0; t < b.read; t += 0.2) out.push({ t, line, eye: this.read(s, 'at', t), up: unit(this.read(s, 'ups', t)), her: this.hers(s, t) });
    });
    return out;
  }

  /** Those with their look: [{eye, look, up, line}], worked out as gaze() will do it, no quicker than is pleasant. `from`: {t, look}, since when it may turn
   *  to them, and from where. */
  watch(stands, mates, from) {
    let { look, t: last } = from;
    return stands.map(({ t, eye, up, line, her }) => {
      look = toward(look, aimed(mates[line], t, eye, her, this.lens), ((QUICK * Math.PI) / 180) * 0.9 * Math.max(0, t - 0.1 - last)); // it starts and arrives softly: that takes a moment
      last = Math.max(last, t - 0.1);
      const d = look[0] * up[0] + look[1] * up[1] + look[2] * up[2];
      return { eye, look, up: unit([up[0] - d * look[0], up[1] - d * look[1], up[2] - d * look[2]]), line: mates[line], her };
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
    // What costs little is asked of all of them first: most places are out of the question by then, and nobody has to know what stands before them.
    let least = 0;
    const views = cams.map((cam) => {
      const { eye, look, up, line } = cam;
      const right = cross3(look, up);
      const own = line.along ? null : this.outline(cam, cam.her);
      const all = points.get(line);
      const open = all.filter((p) => {
        const [a, b, c] = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
        const far = a * look[0] + b * look[1] + c * look[2];
        const [u, v] = [(a * right[0] + b * right[1] + c * right[2]) / far, (a * up[0] + b * up[1] + c * up[2]) / far];
        return !(own && u > own[0] && u < own[2] && v > own[1] && v < own[3]) && far >= 0.5 && Math.abs(u) <= 0.98 * tx && Math.abs(v) <= 0.98 * ty && !outside(eye, p); // she does not dance before it, and it is in the picture
      });
      const px = ((line.em ?? 1) * point) / Math.max(0.5, this.seen(cam, all[7])[2]);
      const whole = line.along ? 0 : 0.6 * (own ? Math.min(1, Math.max(0, -own[0] / tx - 1) + Math.max(0, own[2] / tx - 1) + Math.max(0, -own[1] / ty - 0.95) + Math.max(0, own[3] / ty - 1)) : 1); // and she is to be seen whole
      const known = Math.max(0, 1 - px / LEAST) + whole;
      const lost = all.length - open.length;
      least += each.get(line) * (lost / all.length + known);
      return { eye, line, open, lost, n: all.length };
    });
    let bad = least;
    for (const { eye, line, open, lost, n } of views) {
      if (bad > enough) break;
      let hidden = lost;
      for (const p of open) if (stones.some((o) => blocks(o, eye, p))) hidden++;
      for (const o of stones) if (inFront(o, eye, plates.get(line))) hidden++; // also what is so small that it is between those points
      bad += (each.get(line) * (Math.min(n, hidden) - lost)) / n;
    }
    return bad;
  }

  /** The part of the picture that she needs: [left, bottom, right, top]; null when she is not before the camera. */
  outline(cam, [x, y, z, r, leap]) {
    const [u, v, d] = this.seen(cam, [x, y + leap, z]);
    return d < 2 * r ? null : [(u - WIDE * r) / d, v / d, (u + WIDE * r) / d, (v + TALL * r) / d];
  }

  /** From where the look comes to the first line of a scene, and since when: {t, look}. */
  comes(s, first) {
    const prev = this.scenes[s.k - 1];
    const old = /into|onto/.test(prev?.leave.kind) && prev.boards.at(-1);
    if (old) return { t: old.read, look: prev.leave.fit.unturn(aimed(old, old.read, this.read(prev, 'at', old.read), this.hers(prev, old.read), this.lens)) }; // through the link, from the last one of the scene before
    return { t: s.t, look: unit(this.read(s, 'looks', s.t)) };
  }

  /** Lines that would be read badly get another place near by, or become smaller; from the first to the last, or `back` from the last. True when one has moved. */
  mend(s, back = false) {
    let moved = false;
    const all = this.stanzas(s);
    const trail = this.trail(s);
    const { tx } = this.lens;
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
      const hers = this.ahead(s, (v.t0 + v.read) / 2);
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
      const places = turns.length ? [...PLACES, ...turns.flatMap((a) => PLACES.filter((m) => Math.abs(m.round) < 0.2).map((m) => ({ ...m, round: a + m.round, cost: m.cost + 0.3 * Math.abs(a) })))].sort((a, b) => a.cost - b.cost) : PLACES;
      for (const move of places) {
        if (move.cost >= best.cost) break; // they come in the order of what they cost
        const mates = displaced(v, e, move);
        const [there] = this.stanzas({ boards: mates });
        if (Math.abs(turned(Math.atan2(there.z - e[2], there.x - e[0]) - hers)) > Math.atan(tx) * 0.9 + 0.1) continue; // she would not be in the picture
        const least = move.cost + (next ? 8 * strain(there, next, ends) : 0); // so much it costs in any case; there is time to look at the next one
        if (least >= best.cost) continue;
        const own = this.host(mates[0]).flatMap((it) => boxes(it, HOST));
        if (this.stopped(s, there.x, there.z, 0.5) || this.passes(s, there, v.t0 - 8) || rest.some((o) => cutBy(there, o.stones) || (own.length && cutBy(o, own))) || (own.length && this.meets(trail, own, there.x, there.z, there.w))) continue;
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

  /** A point as the camera sees it: to the right, up, and how far away. */
  seen({ eye, look, up }, p) {
    const d = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
    const r = cross3(look, up);
    return [d[0] * r[0] + d[1] * r[1] + d[2] * r[2], d[0] * up[0] + d[1] * up[1] + d[2] * up[2], d[0] * look[0] + d[1] * look[1] + d[2] * look[2]];
  }

  // ---------------------------------------------------------------- Velody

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

  /** The part of the picture that a board takes: [left, bottom, right, top]. */
  frame(cam, o, area = o) {
    const [w, h] = [area.w * o.fit, area.h * o.fit];
    const y = area.y0 + (area.h - h) * (o.on === 'hang' ? 1 : /wall|wrap/.test(o.on) ? 0.5 : 0);
    const c = [[-0.5, 0], [0.5, 0], [-0.5, 1], [0.5, 1]].map(([i, j]) => this.seen(cam, [o.x - Math.sin(o.facing) * w * i, y + h * j, o.z + Math.cos(o.facing) * w * i]));
    if (c.some((p) => p[2] < 0.3)) return null;
    const [x, v] = [0, 1].map((k) => c.map((p) => p[k] / p[2]));
    return [Math.min(...x), Math.min(...v), Math.max(...x), Math.max(...v)];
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
   *  at a line that is sung or at a link, stands elsewhere or not at all. `clear(item)`: whether it leaves a group its stage as well, see clearing() in ensemble.js. */
  things(s, plan, clear = null) {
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
      for (const side of [-1, 0, 1]) {
        const dx = h[3] * side * 1.6;
        aims.push([h[0] + right[0] * dx, h[1] + h[4] + h[3] * 2.25, h[2] + right[2] * dx]);
      }
      sights.push({ eyes: [eye], aims, x: h[0], z: h[2], far: 16 });
    }
    sights.push(...singalong.sights(this, s));
    const hosts = s.boards.flatMap((b) => b.stones);
    const trail = this.trail(s);
    const free = (item, r, { gap = 0.4, crowd = true, over = false } = {}) => {
      if (this.stopped(s, item.x, item.z, r)) return false;
      if (crowd && taken.some((o) => Math.hypot(o.x - item.x, o.z - item.z) < o.r + r * 0.8 + gap)) return false;
      const [all, hiding] = [false, true].map((soft) => boxes(item, plan.matters, soft));
      for (const b of [...all, ...hiding]) [b.hx, b.hy, b.hz] = [b.hx + 0.12, b.hy + 0.12, b.hz + 0.12];
      if (this.meets(trail, all, item.x, item.z, r)) return false;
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
      return !clear || clear(item);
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
    if (s.crossing) {
      const { item } = s.crossing;
      out.push(item);
      taken.push({ x: item.x, z: item.z, r: plan.forms[item.name].r * item.size });
    }
    const time = (u) => lerp(s.t, s.end, u);
    const along = (m) => { // a point of the line, and the direction there
      const k = clamp(Math.round(m / 0.25), 0, s.points.length - 2);
      const [p, q] = [s.points[k], s.points[k + 1]];
      return [p[0], p[1], Math.atan2(q[1] - p[1], q[0] - p[0])];
    };
    const sets = [...(s.set ?? [])].sort((a, b) => ORDER.indexOf(a.how) - ORDER.indexOf(b.how)); // the great things first
    for (const set of sets) {
      if (set.how === 'cross') continue;
      const form = plan.forms[set.form];
      if (!form) continue;
      const { size, how } = set;
      const at = set.at && this.lines.find((l) => l.n === set.at)?.t;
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
    if (s.crossing) sure.add(s.crossing.item);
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

/** How high the ground is that relief() has laid. Same diagonal as the two triangles of each ground tile in bake.js. */
export function surface(grid, x, z) {
  if (!grid) return 0;
  const { heights, x0, z0, step, nx, nz } = grid;
  const u = (x - x0) / step, v = (z - z0) / step;
  const i = Math.floor(u), j = Math.floor(v);
  if (i < 0 || j < 0 || i >= nx - 1 || j >= nz - 1) return 0;
  const k = j * nx + i, a = u - i, b = v - j;
  return heights[k] * (1 - Math.max(a, b)) + heights[k + nx + 1] * Math.min(a, b) + heights[k + (a > b ? 1 : nx)] * Math.abs(a - b);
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
/** Where the camera at `e` looks when a line is sung: a little along with the voice, and so that she, `her` = [x, y, z, r, leap], is whole in the picture as well.
 *  The words come first where there is no room for both. */
function aimed(o, t, e, her, { tx, ty }) {
  if (o.look) return unit(o.look.map((v, c) => v - e[c])); // the picture is composed around more than the line
  const slide = (clamp((t - o.t0) / (o.t1 - o.t0), 0, 1) - 0.5) * 0.14 * o.w;
  const [x, z] = [o.x + Math.sin(o.facing) * slide - e[0], o.z - Math.cos(o.facing) * slide - e[2]];
  const d = Math.max(0.5, Math.hypot(x, z));
  const [low, high] = o.on === 'road' ? [0, 0.4 * o.h] : [o.whole.y0, o.whole.y0 + o.whole.h];
  const [bottom, top] = [Math.atan((low - e[1]) / d), Math.atan((high - e[1]) / d)];
  let [yaw, pitch] = [Math.atan2(z, x), (bottom + top) / 2];
  const [hx, hz] = [her[0] - e[0], her[2] - e[2]];
  const far = Math.hypot(hx, hz);
  const off = turned(Math.atan2(hz, hx) - yaw);
  const near = smooth((1.1 - Math.abs(off)) / 0.4) * smooth(far / her[3] - 3);
  if (near) {
    const [half, own] = [Math.atan(o.whole.w / 2 / d), Math.atan((WIDE * her[3]) / far)];
    const room = Math.max(0, Math.atan(tx * 0.9) - half);
    yaw += near * clamp((Math.min(-half, off - own) + Math.max(half, off + own)) / 2, -room, room);
    const [foot, head] = [Math.atan((her[1] + her[4] - e[1]) / far), Math.atan((her[1] + her[4] + TALL * her[3] - e[1]) / far)];
    const both = (Math.min(bottom, foot) + Math.max(top, head)) / 2 - 0.05 * ty;
    const half2 = Math.atan(ty * 0.84);
    pitch = lerp(pitch, clamp(both, top - half2, Math.max(top - half2, bottom + half2)), near);
  }
  return [Math.cos(yaw) * Math.cos(pitch), Math.sin(pitch), Math.sin(yaw) * Math.cos(pitch)];
}
/** Where it looks while nobody sings: at her, with as much of the great thing `m` = [x, high, z] as there is room for beside and above her. */
function shown(e, her, { tx, ty }, m, share) {
  const [x, y, z, r, leap] = her;
  const far = Math.max(0.3, Math.hypot(x - e[0], z - e[2]));
  let yaw = Math.atan2(z - e[2], x - e[0]);
  const [foot, head] = [Math.atan((y + leap - e[1]) / far), Math.atan((y + leap + TALL * r - e[1]) / far)];
  let pitch = (foot + head) / 2;
  if (m && share) {
    const d = Math.hypot(m[0] - e[0], m[2] - e[2]);
    const room = Math.max(0, Math.atan(tx * 0.9) - Math.atan((WIDE * r) / far));
    const off = turned(Math.atan2(m[2] - e[2], m[0] - e[0]) - yaw);
    yaw += share * smooth((1.4 - Math.abs(off)) / 0.6) * clamp(off * 0.6, -room, room);
    const up = Math.max(0, Math.atan(ty * 0.84) - (head - foot) / 2);
    pitch += share * clamp((Math.atan((m[1] - e[1]) / Math.max(1, d)) - head) / 2, 0, up);
  }
  return [Math.cos(yaw) * Math.cos(pitch), Math.sin(pitch), Math.sin(yaw) * Math.cos(pitch)];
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
