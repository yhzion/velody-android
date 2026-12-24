// The letters of a song as things with a body. This file knows no page and no graphics card: from the song's time it works out
// where every letter is, how it is bent, and what it pushes, and writes that down as numbers for whoever draws them.
//
// Every word has three lives. It comes (`in`), is there and can be read from just before it is sung until its line ends
// (`hold`), and then belongs to gravity (`out`). The first two are formulas of the song's time, so a word is right in every
// frame, late or not, after a jump too. The third is played by tumble.js in ticks of 1/60 s, and what is left over from one line
// is floor, wind and debris for the next until the section ends.
//
// The three are written in a small notation, "key:value key:value ...", by whoever directs the song. Anything can be combined;
// NAMES are quick words for combinations that are good already. Every number is held within LIMITS.
import { Tumble, TICK, MOST } from './tumble.js';
import { ROOM } from './field.js';
import { SIGNS, trace } from './signs.js';

export const SIZE = 48; // numbers for one piece
export const PIECES = 420;
const G = 2400; // px/s²: what "1" of gravity is
const LEAD = 0.06; // s: so much before it is sung a word is in its place
const CAP = 30; // letters that lie about
const STAGGER = 0.05;
const CLEAR = 0.12; // s: so quickly a line is gone that clears the picture for the next one (out="clear:1")
const DOOR = 0.7; // s: so long the eye flies through a word
const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
const lerp = (a, b, t) => a + (b - a) * t;
const light = (c) => c[0] ** 2.2 * 0.2126 + c[1] ** 2.2 * 0.7152 + c[2] ** 2.2 * 0.0722;
const far = (a, b) => (Math.max(light(a), light(b)) + 0.05) / (Math.min(light(a), light(b)) + 0.05) > 4.5;
/** The colour of a palette that shines most: neon is never plain white. */
const brightest = (colors, or) => colors.reduce((a, b) => (shine(b) > shine(a) ? b : a), or);
const shine = (c) => (Math.max(...c) - Math.min(...c)) * (0.4 + light(c));
const smooth = (t) => (t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t));

/** The same number for the same names, between 0 and 1. */
export function chance(seed, a = 0, b = 0) {
  let h = (seed ^ Math.imul(a + 1, 0x9e3779b1) ^ Math.imul(b + 1, 0x85ebca6b)) >>> 0;
  h = Math.imul(h ^ (h >>> 15), 0x2c1b3c6d);
  h = Math.imul(h ^ (h >>> 12), 0x297a2d39);
  return ((h ^ (h >>> 15)) >>> 0) / 4294967296;
}
export const seedOf = (text) => {
  let h = 2166136261;
  for (const c of text) h = Math.imul(h ^ c.codePointAt(0), 16777619);
  return h >>> 0;
};

// ------------------------------------------------------------------ the notation

const LIMITS = {
  in: { time: [0.08, 3], spread: [0, 2], spin: [-3, 3], size: [0, 8], yaw: [-2, 2], pitch: [-2, 2], puff: [-1, 1], melt: [0, 1], stretch: [0.05, 5], wide: [0.05, 5], weight: [-1, 1], see: [0, 1],
    scatter: [0, 1], bounce: [0, 1], solid: [0, 1], fps: [0, 24], wipe: [0, 1], lead: [0.04, 2.5], wait: [0, 1], twist: [-2, 2], far: [-900, 500], hit: [0, 2] },
  hold: { turn: [-14, 14], lean: [-0.35, 0.35], bend: [-0.7, 0.7], wave: [0, 1], sway: [0, 14], stretch: [0.6, 3.2], wide: [0.6, 2], weight: [-0.4, 0.35], puff: [0, 1], twist: [-0.5, 0.5], melt: [0, 0.12],
    yaw: [-0.12, 0.12], pitch: [-0.12, 0.12], beat: [0, 0.3], shake: [0, 1], drift: [-0.3, 0.3], echo: [0, 6], gap: [-1.5, 1.5], line: [0, 1], glow: [0, 1], hang: [0, 1], zoom: [0.6, 1.6], fps: [0, 24], deep: [0, 1], merge: [0, 1] },
  out: { g: [-2, 2], wind: [-2, 2], push: [-3, 3], burst: [0, 3], spin: [-4, 4], bounce: [0, 0.9], grip: [0, 1], drag: [0, 6], heavy: [0.2, 6], melt: [0, 1], puff: [-1, 1], weight: [-1, 1], stay: [0.3, 10], tie: [0, 3],
    size: [0.2, 3], cut: [2, 8], fade: [0, 1], level: [0, 1], hop: [0, 2], late: [0, 4], yaw: [-2, 2], zoom: [0.05, 3], pull: [-3, 3], door: [0, 1], clear: [0, 1] },
};
const EDGES = { top: [0, -1], bottom: [0, 1], left: [-1, 0], right: [1, 0], above: [0, -0.3], below: [0, 0.3] };

/** Quick words, each for coming, being there and going. */
export const NAMES = {
  drop: { in: 'from:top law:fall time:.5 spin:.12 spread:.16 bounce:.35 hit:1', hold: 'beat:.03', out: 'g:0,1 bounce:.28 spin:.3 burst:.12' },
  stack: { in: 'from:top law:fall time:.42 spread:.3 bounce:.1 hit:1.4', hold: 'beat:.02', out: 'g:0,1 bounce:.05 grip:.9 heavy:3' },
  push: { in: 'from:right law:glide each:line time:.55 solid:1 hit:.6', hold: 'lean:-.06', out: 'push:-1.1,-.1 g:0,1 grip:.35' },
  swing: { in: 'from:top law:spring time:.8 spread:.2', hold: 'hang:1 sway:6', out: 'g:0,1 bounce:.35 spin:.6' },
  float: { in: 'from:bottom law:glide time:1.6 spread:.5 scatter:.2 see:0 size:.7', hold: 'wave:.2 drift:0,-.01', out: 'g:0,-.12 drag:1.4 spin:.25 burst:.08' },
  magnet: { in: 'from:around law:pull time:.7 spin:.8 spread:.12 each:jamo hit:.7', hold: 'beat:.05', out: 'g:0,0 pull:centre,1.2 drag:.6 spin:1 burst:.6' },
  blow: { in: 'from:left law:glide time:1.1 spread:.35 scatter:.35 spin:.7 yaw:1', hold: 'lean:.1 wave:.12', out: 'g:0,.1 wind:1.1,-.12 drag:.4 spin:1' },
  throw: { in: 'from:her law:arc time:.6 spin:1 size:.2 spread:.14 hit:1', hold: 'beat:.05', out: 'push:.6,-1 g:0,1 bounce:.6 spin:1.4' },
  shatter: { in: 'law:grow size:1.35 time:.16 see:0 hit:1.2', hold: 'shake:.05', out: 'each:shard cut:6 burst:1 g:0,1 bounce:.3 spin:1.6' },
  melt: { in: 'from:above law:glide melt:1 time:.7 see:0', hold: 'melt:.02>.12 merge:.5', out: 'melt:1 g:0,.05 drag:5 fade:.6 stay:2.4' },
  merge: { in: 'from:centre law:spring each:letter size:.3 time:.7 puff:.6', hold: 'puff:.25 wave:.1 merge:1', out: 'pull:centre,1 g:0,0 drag:2 puff:.6' },
  ribbon: { in: 'from:right law:glide time:1 spread:.6 see:0', hold: 'bend:.18 wave:.5', out: 'tie:.4 g:0,.7 drag:.5' },
  inflate: { in: 'law:grow size:.5 weight:-.5 time:.35 hit:.5', hold: 'puff:.1>.9 weight:0>.3 beat:.08', out: 'g:0,-.35 puff:1 drag:.8 spin:.2 bounce:.7' },
  jamo: { in: 'each:jamo from:around law:spring spin:.6 time:.6 spread:.2 hit:.8', hold: 'beat:.03', out: 'each:jamo g:0,1 bounce:.4 burst:.25 spin:.6' },
  brush: { in: 'wipe:1 time:.45 spread:.35', hold: 'lean:.03', out: 'melt:.5 fade:1 g:0,.03 drag:3' },
  stretch: { in: 'stretch:.05 time:.3 hit:.4', hold: 'stretch:1>2.6', out: 'g:0,1 burst:.3 bounce:.5' },
  echo: { in: 'see:0 time:.2', hold: 'echo:3 gap:0,.86 line:0', out: 'fade:1 g:0,0 drag:4' },
  still: { in: 'see:0 time:.35', hold: '', out: 'fade:1 g:0,0 drag:6' },
};

/** "a b:1,2 c:0>1" to {b: [[1, 1], [2, 2]], c: [[0, 1]]}: every number as where it begins and where it ends. Words stay words. */
export function read(text, phase) {
  const out = {};
  const tidy = String(text ?? '').trim().toLowerCase().replace(/\s*([:=,>])\s*/g, '$1');
  for (const token of tidy.split(/[\s;]+/).slice(0, 40)) {
    const [, key, value] = /^([a-z]+)[:=]([\w.,>#-]+)$/.exec(token) ?? [];
    const limits = LIMITS[phase][key ?? token];
    if (!key) {
      if (NAMES[token]) Object.assign(out, read(NAMES[token][phase], phase));
      else if (limits) out[token] = [[limits[1] * 0.35, limits[1] * 0.35]]; // named without a number: some of it
      continue;
    }
    out[key] = value.split(',').slice(0, 3).map((v) => {
      const [a, b = a] = v.split('>');
      const [x, y] = [parseFloat(a), parseFloat(b)];
      if (!Number.isFinite(x) || !Number.isFinite(y)) return v;
      return limits ? [clamp(x, ...limits), clamp(y, ...limits)] : [clamp(x, -8, 8), clamp(y, -8, 8)];
    });
  }
  return out;
}
const num = (o, key, or = 0, n = 0) => (Array.isArray(o[key]?.[n]) ? o[key][n][0] : or);
const word = (o, key, or = '', n = 0) => (typeof o[key]?.[n] === 'string' ? o[key][n] : or);

// ------------------------------------------------------------------ a letter's drawing

/** What is needed of a letter again and again: its box, and the pieces it can come apart into, each with its corner points in the
 *  letter's field (0..1), its middle from the letter's middle, and its hulls around that, in thousandths of an em. */
export class Glyph {
  constructor(name, shape) {
    this.name = name;
    this.shape = shape;
    this.w = shape.w;
    let [x0, x1, y0, y1] = [Infinity, -Infinity, Infinity, -Infinity];
    this.boxes = shape.p.map((part) => {
      const b = [Infinity, -Infinity, Infinity, -Infinity];
      for (const piece of part.c) for (let k = 0; k < piece[0].length; k += 2) {
        b[0] = Math.min(b[0], piece[0][k]); b[1] = Math.max(b[1], piece[0][k]);
        b[2] = Math.min(b[2], piece[0][k + 1]); b[3] = Math.max(b[3], piece[0][k + 1]);
      }
      [x0, x1, y0, y1] = [Math.min(x0, b[0]), Math.max(x1, b[1]), Math.min(y0, b[2]), Math.max(y1, b[3])];
      return b;
    });
    if (!(x1 > x0)) [x0, x1, y0, y1] = [0, shape.w || 300, -300, 0];
    Object.assign(this, { x0, x1, y0, y1, cx: (x0 + x1) / 2, cy: (y0 + y1) / 2 });
    this.half = Math.max(x1 - x0, y1 - y0) / 2 + ROOM * 1000;
    this.slot = -1; // its layer on the graphics card, given by whoever draws
    this.whole = [this.piece(3, [0, 0, 1, 0, 1, 1, 0, 1], shape.p.flatMap((p) => p.h.slice(0, 1)).slice(0, 3))];
    this.shards = new Map();
  }

  piece(channel, quad, hulls, cut = 0) {
    const [mx, my] = [(quad[0] + quad[2] + quad[4] + quad[6]) / 4, (quad[1] + quad[3] + quad[5] + quad[7]) / 4];
    const [px, py] = [(mx - 0.5) * 2 * this.half, (my - 0.5) * 2 * this.half];
    return { channel, quad, cut, px, py, hulls: hulls.map((h) => Float32Array.from(h, (v, k) => (k % 2 ? v - this.cy - py : v - this.cx - px))) };
  }

  get parts() {
    if (this.shape.p.length < 2) return this.whole;
    return (this.jamo ??= this.shape.p.map((p, k) => {
      const u = (v) => clamp((v - this.cx) / (2 * this.half) + 0.5, 0, 1);
      const w = (v) => clamp((v - this.cy) / (2 * this.half) + 0.5, 0, 1);
      const r = ROOM * 1000;
      const [x0, x1, y0, y1] = this.boxes[k];
      const [a, b, c, d] = [u(x0 - r), u(x1 + r), w(y0 - r), w(y1 + r)];
      return this.piece(k, [a, c, b, c, b, d, a, d], p.h);
    }));
  }

  /** The point that is deepest in its ink. */
  get heart() {
    if (this.deepest) return this.deepest;
    let best = -Infinity;
    for (let i = 1; i < 24; i++) for (let j = 1; j < 24; j++) {
      const [x, y] = [lerp(this.x0, this.x1, i / 24), lerp(this.y0, this.y1, j / 24)];
      for (const part of this.shape.p) for (const piece of part.c) {
        let [odd, near] = [false, Infinity];
        for (const c of piece) for (let k = 0; k < c.length; k += 2) {
          const [ax, ay, bx, by] = [c[k], c[k + 1], c[(k + 2) % c.length], c[(k + 3) % c.length]];
          if (ay > y !== by > y && x < ((bx - ax) * (y - ay)) / (by - ay) + ax) odd = !odd;
          const t = clamp(((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / ((bx - ax) ** 2 + (by - ay) ** 2 || 1), 0, 1);
          near = Math.min(near, Math.hypot(ax + (bx - ax) * t - x, ay + (by - ay) * t - y));
        }
        if (odd && near > best) [best, this.deepest] = [near, [x, y]];
      }
    }
    return (this.deepest ??= [this.cx, this.cy]);
  }

  /** Broken into about `n` pieces along straight cracks; the same way for the same seed. */
  broken(n, seed) {
    const key = `${n} ${seed % 5}`;
    if (this.shards.has(key)) return this.shards.get(key);
    const r = (ROOM * 1000) / (2 * this.half);
    let quads = [[r, r, 1 - r, r, 1 - r, 1 - r, r, 1 - r]];
    for (let k = 0; quads.length < n; k++) {
      const next = [];
      for (const q of quads) {
        const [s, t] = [0.3 + 0.4 * chance(seed % 5, k, next.length), 0.3 + 0.4 * chance(seed % 5, k + 50, next.length)];
        const at = (i, j, m) => [lerp(q[i * 2], q[j * 2], m), lerp(q[i * 2 + 1], q[j * 2 + 1], m)];
        const wide = Math.hypot(q[2] - q[0], q[3] - q[1]) + Math.hypot(q[4] - q[6], q[5] - q[7]) > Math.hypot(q[6] - q[0], q[7] - q[1]) + Math.hypot(q[4] - q[2], q[5] - q[3]);
        if (wide) {
          const [a, b] = [at(0, 1, s), at(3, 2, t)];
          next.push([q[0], q[1], ...a, ...b, q[6], q[7]], [...a, q[2], q[3], q[4], q[5], ...b]);
        } else {
          const [a, b] = [at(0, 3, s), at(1, 2, t)];
          next.push([q[0], q[1], q[2], q[3], ...b, ...a], [...a, ...b, q[4], q[5], q[6], q[7]]);
        }
      }
      quads = next;
    }
    const pieces = [];
    for (const q of quads) {
      const corners = q.map((v, k) => (v - 0.5) * 2 * this.half + (k % 2 ? this.cy : this.cx));
      let ink = 0;
      const hulls = [];
      for (const part of this.shape.p) for (const piece of part.c) {
        for (const c of piece) ink += Math.abs(area(clip(c, corners))) * (c === piece[0] ? 1 : -1);
      }
      if (ink < 1500) continue;
      for (const part of this.shape.p) for (const h of part.h) {
        const c = clip(h, corners);
        if (Math.abs(area(c)) > 900) hulls.push(c.slice(0, 16));
      }
      if (hulls.length) pieces.push(this.piece(3, q, hulls.sort((a, b) => Math.abs(area(b)) - Math.abs(area(a))).slice(0, 2), 1));
    }
    this.shards.set(key, pieces);
    return pieces;
  }
}

const area = (c) => {
  let s = 0;
  for (let k = 0, n = c.length; k < n; k += 2) s += c[k] * c[(k + 3) % n] - c[(k + 2) % n] * c[k + 1];
  return s / 2;
};
/** The part of an outline that lies in a convex shape. */
function clip(c, box) {
  const turn = area(box) > 0 ? 1 : -1;
  let out = [...c];
  for (let e = 0; e < box.length && out.length; e += 2) {
    const [ax, ay, bx, by] = [box[e], box[e + 1], box[(e + 2) % box.length], box[(e + 3) % box.length]];
    const side = (x, y) => ((bx - ax) * (y - ay) - (by - ay) * (x - ax)) * turn;
    const next = [];
    for (let k = 0; k < out.length; k += 2) {
      const [px, py, qx, qy] = [out[k], out[k + 1], out[(k + 2) % out.length], out[(k + 3) % out.length]];
      const [p, q] = [side(px, py), side(qx, qy)];
      if (p >= 0) next.push(px, py);
      if (p * q < 0) next.push(px + ((qx - px) * p) / (p - q), py + ((qy - py) * p) / (p - q));
    }
    out = next;
  }
  return out;
}

// ------------------------------------------------------------------ setting a line

/** Where every letter of a line stands: sets x, y, em (px) and turn of each. `box` is {x, y, w, h} in px. */
export function compose(line) {
  const { box, words } = line;
  for (const w of words) {
    let x = 0;
    w.y0 = Infinity;
    w.y1 = -Infinity;
    for (const l of w.letters) {
      const g = l.glyph;
      l.dx = x + g.cx;
      l.dy = g.cy;
      x += g.w + (line.space ?? 0) * 1000;
      w.y0 = Math.min(w.y0, g.y0);
      w.y1 = Math.max(w.y1, g.y1);
    }
    const [a, z] = [w.letters[0], w.letters.at(-1)];
    w.x0 = a.dx - (a.glyph.cx - a.glyph.x0);
    w.x1 = z.dx + (z.glyph.x1 - z.glyph.cx);
  }
  const free = words.some((w) => w.at);
  if (line.path && !free) return along(line);
  const rows = line.set === 'column' ? null : line.rows ?? breakRows(line);
  if (line.set === 'column') columns(line);
  else place(line, rows);
  if (free) for (const w of words) if (w.at) { // where whoever wrote it wants it, within the box
    const [cx, cy] = [box.x + (box.w * clamp(w.at[0], 0, 100)) / 100, box.y + (box.h * clamp(w.at[1], 0, 100)) / 100];
    const b = extent(w);
    const k = Math.min(1, box.w / (b.x1 - b.x0), box.h / (b.y1 - b.y0));
    const [mx, my] = [(b.x0 + b.x1) / 2, (b.y0 + b.y1) / 2];
    const [hw, hh] = [((b.x1 - b.x0) / 2) * k, ((b.y1 - b.y0) / 2) * k];
    const [tx, ty] = [clamp(cx, box.x + hw, box.x + box.w - hw), clamp(cy, box.y + hh, box.y + box.h - hh)];
    for (const l of w.letters) Object.assign(l, { x: tx + (l.x - mx) * k, y: ty + (l.y - my) * k, em: l.em * k });
  }
  if (free) partWords(words, box);
  for (const w of words) if (w.turn) {
    const b = extent(w);
    const [mx, my, c, s] = [(b.x0 + b.x1) / 2, (b.y0 + b.y1) / 2, Math.cos(w.turn), Math.sin(w.turn)];
    for (const l of w.letters) {
      const [x, y] = [l.x - mx, l.y - my];
      Object.assign(l, { x: mx + x * c - y * s, y: my + x * s + y * c, turn: w.turn });
    }
  }
}

/** Words that were put on each other go apart, the later one downwards or upwards, and all shrink if they must. */
function partWords(words, box) {
  for (let round = 0; round < 24; round++) {
    let moved = false;
    for (let i = 0; i < words.length; i++) for (let j = i + 1; j < words.length; j++) {
      const [a, b] = [extent(words[i]), extent(words[j])];
      const [ox, oy] = [Math.min(a.x1, b.x1) - Math.max(a.x0, b.x0) + 8, Math.min(a.y1, b.y1) - Math.max(a.y0, b.y0) + 6];
      if (ox <= 0 || oy <= 0) continue;
      moved = true;
      const [dx, dy] = ox < oy ? [ox * (b.x0 + b.x1 > a.x0 + a.x1 ? 0.5 : -0.5), 0] : [0, oy * (b.y0 + b.y1 >= a.y0 + a.y1 ? 0.5 : -0.5)];
      for (const [w, k] of [[words[i], -1], [words[j], 1]]) {
        const e = extent(w);
        const [mx, my] = [clamp(dx * k, box.x - e.x0, box.x + box.w - e.x1), clamp(dy * k, box.y - e.y0, box.y + box.h - e.y1)];
        for (const l of w.letters) Object.assign(l, { x: l.x + mx, y: l.y + my });
      }
    }
    if (!moved) return;
    if (round % 6 === 5) for (const w of words) {
      const e = extent(w);
      const [mx, my] = [(e.x0 + e.x1) / 2, (e.y0 + e.y1) / 2];
      for (const l of w.letters) Object.assign(l, { x: mx + (l.x - mx) * 0.86, y: my + (l.y - my) * 0.86, em: l.em * 0.86 });
    }
  }
}

export function extent(w) {
  const b = { x0: Infinity, x1: -Infinity, y0: Infinity, y1: -Infinity };
  for (const l of w.letters) {
    const [hw, hh] = [((l.glyph.x1 - l.glyph.x0) * l.em) / 2000, ((l.glyph.y1 - l.glyph.y0) * l.em) / 2000];
    b.x0 = Math.min(b.x0, l.x - hw); b.x1 = Math.max(b.x1, l.x + hw);
    b.y0 = Math.min(b.y0, l.y - hh); b.y1 = Math.max(b.y1, l.y + hh);
  }
  return b;
}

const GAP = 300; // between words, thousandths
const LEADING = 0.13; // between rows, of their size
/** Natural width and height of words side by side, in em of a word of size 1. */
function measure(row) {
  let [w, up, down] = [0, 0, 0];
  row.forEach((o, k) => {
    w += (o.x1 - o.x0) * o.size + (k ? GAP * Math.min(o.size, row[k - 1].size) : 0);
    up = Math.max(up, -o.y0 * o.size);
    down = Math.max(down, o.y1 * o.size);
  });
  return { w: w / 1000, up: up / 1000, down: down / 1000, h: (up + down) / 1000 };
}

/** The sizes of rows in a box: every row as wide as it can be, none more than three times another one. */
function sizes(rows, box, even) {
  const m = rows.map(measure);
  const wide = m.map((r) => box.w / r.w);
  const least = Math.min(...wide);
  const em = wide.map((k) => (even ? least : Math.min(k, least * 3, (box.h * 0.94) / 0.8)));
  const high = em.reduce((s, k, i) => s + k * m[i].h, 0) + em.slice(1).reduce((s, k, i) => s + LEADING * Math.min(k, em[i]), 0);
  const fit = Math.min(1, box.h / high);
  return { m, em: em.map((k) => k * fit), high: high * fit };
}

/** The breaks with which the words take most of their box. */
function breakRows(line) {
  const { words, box } = line;
  const n = words.length;
  let best = null;
  for (let bits = 0; bits < 1 << Math.min(n - 1, 9); bits++) {
    const rows = [[words[0]]];
    for (let k = 1; k < n; k++) (bits >> (k - 1)) & 1 ? rows.push([words[k]]) : rows.at(-1).push(words[k]);
    if (rows.length > 6) continue;
    const { m, em } = sizes(rows, box, line.set !== 'fill');
    const ink = em.reduce((s, k, i) => s + k * k * m[i].w * m[i].h, 0) / (box.w * box.h);
    const small = Math.min(...em) / Math.max(...em);
    const score = ink + 0.18 * small - 0.03 * rows.length;
    if (!best || score > best.score) best = { score, rows };
  }
  return best.rows;
}

function place(line, rows) {
  const { box, set, align: [ax, ay] } = line;
  const { m, em, high } = sizes(rows, box, set !== 'fill');
  let y = box.y + (box.h - high) * (ay === 'top' ? 0 : ay === 'bottom' ? 1 : 0.5);
  rows.forEach((row, i) => {
    const free = box.w - m[i].w * em[i];
    let x = box.x + free * (set === 'stairs' ? (rows.length > 1 ? i / (rows.length - 1) : 0.5) : ax === 'left' ? 0 : ax === 'right' ? 1 : 0.5);
    const base = y + m[i].up * em[i];
    row.forEach((w, k) => {
      if (k) x += (GAP / 1000) * Math.min(w.size, row[k - 1].size) * em[i];
      const size = w.size * em[i];
      for (const l of w.letters) Object.assign(l, { x: x + ((l.dx - w.x0) / 1000) * size, y: base + (l.dy / 1000) * size, em: size, turn: 0 });
      x += ((w.x1 - w.x0) / 1000) * size;
    });
    y += m[i].h * em[i] + LEADING * Math.min(em[i], em[i + 1] ?? em[i]);
  });
}

/** Words as columns, letter under letter. */
function columns(line) {
  const { box, words } = line;
  const high = words.map((w) => w.letters.reduce((s, l) => s + (l.glyph.y1 - l.glyph.y0) + 90, -90) / 1000);
  const wide = words.map((w) => Math.max(...w.letters.map((l) => l.glyph.x1 - l.glyph.x0)) / 1000);
  const em = Math.min(box.w / (wide.reduce((a, b) => a + b, 0) + 0.35 * (words.length - 1)), box.h / Math.max(...high));
  let x = box.x + (box.w - em * (wide.reduce((a, b) => a + b, 0) + 0.35 * (words.length - 1))) / 2;
  words.forEach((w, k) => {
    const size = Math.min(em * Math.min(w.size, 1.4), box.h / high[k]);
    let y = box.y + (words.length > 1 ? ((box.h - high[k] * size) * k) / (words.length - 1) : (box.h - high[k] * size) / 2);
    for (const l of w.letters) {
      const h = ((l.glyph.y1 - l.glyph.y0) / 1000) * size;
      Object.assign(l, { x: x + (wide[k] * em) / 2, y: y + h / 2, em: size, turn: 0 });
      y += h + 0.09 * size;
    }
    x += (wide[k] + 0.35) * em;
  });
}

/** Letters on a line that somebody drew, in hundredths of the box. */
function along(line) {
  const { box, words, path } = line;
  const pts = path.map(([x, y]) => [box.x + (x * box.w) / 100, box.y + (y * box.h) / 100]);
  const run = [0];
  for (let k = 1; k < pts.length; k++) run.push(run[k - 1] + Math.hypot(pts[k][0] - pts[k - 1][0], pts[k][1] - pts[k - 1][1]));
  const long = run.at(-1);
  const m = measure(words);
  let em = Math.min(long / m.w, box.h * 0.5, box.w * 0.4);
  const set = (from) => { // returns how much of the line is taken; where it bends letters need more room
    let [s, k, last] = [from, 1, null];
    words.forEach((w, i) => {
      if (i) s += (GAP / 1000) * Math.min(w.size, words[i - 1].size) * em;
      const size = w.size * em;
      w.letters.forEach((l, j) => {
        const half = ((l.glyph.x1 - l.glyph.x0) / 2000) * size;
        s += j ? ((l.dx - w.letters[j - 1].dx) / 1000) * size : half;
        for (let tries = 0; ; tries++) {
          const at = clamp(s, 0, long);
          while (k < pts.length - 1 && run[k] < at) k++;
          const t = (at - run[k - 1]) / (run[k] - run[k - 1] || 1);
          const [a, b] = [pts[k - 1], pts[k]];
          const turn = Math.atan2(b[1] - a[1], b[0] - a[0]);
          const up = ((l.dy + 360) / 1000) * size; // the middle of the letters runs along it
          Object.assign(l, { x: lerp(a[0], b[0], t) - Math.sin(turn) * up, y: lerp(a[1], b[1], t) + Math.cos(turn) * up, em: size, turn });
          const bent = last ? Math.abs(turn - last.turn) : 0;
          if (!last || tries > 40 || Math.hypot(l.x - last.x, l.y - last.y) >= (half + last.half) * (1.02 + 0.32 * Math.min(1, bent))) {
            last = { x: l.x, y: l.y, half, turn };
            break;
          }
          s += size * 0.03;
        }
      });
      s += (((w.letters.at(-1).glyph.x1 - w.letters.at(-1).glyph.x0) / 2000)) * size;
    });
    return s - from;
  };
  let taken = set(0);
  for (let round = 0; round < 12 && taken > long; round++) {
    em *= Math.max(0.7, (long / taken) * 0.985);
    taken = set(0);
  }
  set(Math.max(0, (long - taken) / 2));
  const all = words.map(extent); // back into the box, whatever was drawn
  const b = { x0: Math.min(...all.map((e) => e.x0)), x1: Math.max(...all.map((e) => e.x1)), y0: Math.min(...all.map((e) => e.y0)), y1: Math.max(...all.map((e) => e.y1)) };
  const f = Math.min(1, box.w / (b.x1 - b.x0), box.h / (b.y1 - b.y0));
  const [cx, cy] = [(b.x0 + b.x1) / 2, (b.y0 + b.y1) / 2];
  const [hw, hh] = [((b.x1 - b.x0) / 2) * f, ((b.y1 - b.y0) / 2) * f];
  const [tx, ty] = [clamp(cx, box.x + hw, box.x + box.w - hw), clamp(cy, box.y + hh, box.y + box.h - hh)];
  for (const w of words) for (const l of w.letters) Object.assign(l, { x: tx + (l.x - cx) * f, y: ty + (l.y - cy) * f, em: l.em * f });
}

// ------------------------------------------------------------------ the letters of a song

const POSE = { x: 0, y: 0, z: 0, a: 0, sx: 1, sy: 1, lean: 0, yaw: 0, pitch: 0, bend: 0, wave: 0, twist: 0, melt: 0, puff: 0, weight: 0, line: 0, wipe: 1, heat: 0, glow: 0, see: 1, mix: 0, sign: -1, deep: 1, one: 0, dim: 0, em: 1, merge: 0, l: null, r: null };
const NONE = { ...POSE };

export class Type {
  constructor() {
    this.pieces = new Float32Array(PIECES * SIZE);
    this.count = 0; // pieces of this frame
    this.behind = 0; // so many of them are debris, and come first
    this.world = new Tumble();
    this.body = Array.from({ length: MOST }, () => null); // what is known of every body beside its movement
    this.gone = Array.from({ length: MOST }, () => ({ on: false }));
    this.next = 0;
    this.lines = new Map(); // name -> line, in the order they are sung
    this.beats = null;
    this.look = { ink: [1, 1, 1], ground: [0, 0, 0], colors: [[1, 1, 1]] };
    this.matter = { hop: 0.5, glows: false }; // what it is made of has habits, too
    this.her = { n: 0, c: new Float32Array(24), last: new Float32Array(24) };
    this.things = { n: 0, c: new Float32Array(32) }; // cut-out pictures and solid things of the scene: middle x, y, width, height
    this.signs = new Map(); // name -> Glyph
    this.tick = this.want = 0;
    this.behindTime = false; // the world is still catching up with a jump
    this.cap = CAP;
    this.least = null; // px; the smallest letters, where the page does not tell
    this.threads = true; // what hangs, hangs on something
    this.there = 1; // how much of all of it can be seen
    this.size(400, 800);
  }

  size(w, h, floor = h) {
    if (this.w === w && this.h === h && this.floor === floor) return;
    Object.assign(this, { w, h, floor });
    this.world.bounds(floor, NaN, 0, w);
    for (const line of this.lines.values()) this.lay(line);
    if (this.order) this.makeRoom();
    this.again();
  }

  /** Beats, downbeats (numbers of beats), sections (seconds) and the loudness curves of the song. */
  music(beats) {
    this.beats = beats;
  }

  /** A drawing by its name, or by its path in a square of 100. */
  sign(name) {
    if (!name) return null;
    if (!this.signs.has(name)) {
      const d = SIGNS[name] ?? (/^m/i.test(name) ? name : null);
      const shape = d && trace(d);
      this.signs.set(name, shape ? new Glyph(`sign ${name}`, shape) : null);
    }
    return this.signs.get(name);
  }

  /** A line to be sung: {name, box, words: [{text, t, end, size, letters: [{glyph, t}], in, hold, out}], until, set, align, path, in, hold,
   *  out, color, seed}. All times are of the song. One that is known already is replaced. `waits`: all of it stands there from `shown` on without light, and
   *  every letter lights up when it is sung; `over`: when the line has been read, for one that stays; `asks`: he is to sing its coloured words, which
   *  are plain until then; `quick`: it is there at once. */
  line(l) {
    l.seed = seedOf(l.name + l.words.map((w) => w.text).join(' '));
    l.align ??= ['center', 'center'];
    l.words = l.words.filter((w) => w.letters.length);
    if (!l.words.length) return;
    const [i, h, o] = ['in', 'hold', 'out'].map((p) => read(l[p], p));
    l.words.forEach((w, k) => {
      w.size = clamp(w.size ?? 1, 0.4, 4);
      w.come = w.in ? { ...i, ...read(w.in, 'in') } : i;
      w.stay = w.hold ? { ...h, ...read(w.hold, 'hold') } : h;
      w.go = w.out ? { ...o, ...read(w.out, 'out') } : o;
      w.k = k;
      w.sign = this.sign(w.as);
      const each = word(w.come, 'each', 'letter');
      const first = l.words[0].t;
      w.T = Math.min(each === 'line' ? first : w.t, w.t) - Math.min(num(w.come, 'lead', LEAD), each === 'line' ? 9 : Math.max(LEAD, w.t - (l.free ?? -9)));
      const time = num(w.come, 'time', 0.4);
      const spread = Math.min(num(w.come, 'spread', STAGGER * w.letters.length), time * 2.5);
      const order = word(w.come, 'order');
      const n = w.letters.length;
      w.letters.forEach((c, m) => {
        c.word = w;
        c.k = m;
        const rank = order === 'random' ? chance(l.seed, k, m) : order === 'back' ? 1 - m / Math.max(1, n - 1) : order === 'middle' ? Math.abs(m / Math.max(1, n - 1) - 0.5) * 2 : n > 1 ? m / (n - 1) : 1;
        c.T = c.due = w.T - (each === 'word' || each === 'line' ? 0 : spread * (1 - rank));
        c.from = c.start = c.T - time;
        c.old = null;
      });
      if (l.asks) for (const c of w.letters) c.T = c.due = c.t - LEAD; // each fills just when the voice is at it: by that he knows when to come in
      if (l.waits) for (const c of w.letters) c.from = c.start = Math.min(l.shown, c.T - 0.05);
      w.from = Math.min(...w.letters.map((c) => c.from));
    });
    // When each word is let go: with its line, or one after another as soon as all of it has been sung. A line stays whole that long.
    l.sung = Math.max(...l.words.map((w) => w.end)) + 0.08;
    l.words.forEach((w) => {
      const at = /^(word|sung)$/.test(word(w.go, 'when')) ? l.sung + 0.1 * w.k : l.until - 0.02;
      w.let = w.release = clamp(at + num(w.go, 'late'), l.sung, Math.max(l.sung, l.until));
    });
    l.from = Math.min(...l.words.map((w) => w.from));
    l.begins = Math.min(...l.words.map((w) => w.T));
    l.gone = Math.max(...l.words.map((w) => w.release));
    this.lay(l);
    const old = this.lines.get(l.name);
    this.lines.set(l.name, l);
    if (old && old.from < this.tick * TICK && old.gone > this.tick * TICK - 1 && old.until !== l.until) l.known = old.known;
    this.order = [...this.lines.values()].sort((a, b) => a.words[0].t - b.words[0].t);
    this.makeRoom();
    if (l.gone < this.want * TICK) this.again();
  }

  /** Where the next line comes to the place of a word, that word is let go just before, as soon as it has been sung. */
  makeRoom() {
    this.order.forEach((l, i) => {
      const next = this.order[i + 1];
      if (!i) for (const w of l.words) for (const c of w.letters) c.from = c.start;
      let free = -Infinity; // from when on the next line has its place for itself
      for (const w of l.words) {
        w.release = w.let;
        for (const o of next?.words ?? []) {
          const [a, b] = [w.box, o.box];
          if (a.x0 >= b.x1 || b.x0 >= a.x1 || a.y0 >= b.y1 || b.y0 >= a.y1) continue;
          w.release = Math.min(w.release, Math.max(l.sung, o.T - 0.14));
          free = Math.max(free, w.release - 0.04);
        }
      }
      if (next && l.words.every((w) => num(w.go, 'clear'))) { // two lines are never seen at once, wherever they stand
        const comes = Math.min(...next.words.map((o) => o.T));
        const sung = (w) => Math.max(...w.letters.map((c) => c.t));
        const breath = comes - Math.max(...l.words.map(sung)) < CLEAR + 0.26; // sung in one breath: its words go one by one, each when it has been read
        for (const w of l.words) w.release = Math.min(w.let, Math.max(breath ? sung(w) + (w.k === l.words.length - 1 ? 0.06 : 0.16) : l.sung - 0.08, comes - CLEAR - 0.1));
        free = Math.max(...l.words.map((w) => w.release)) + CLEAR;
        for (const o of next.words) for (const c of o.letters) c.T = Math.max(c.due, Math.min(free + 0.08, breath && !o.k ? o.t - 0.02 : o.T)); // a wide swarm has less time, not less room
      } else for (const o of next?.words ?? []) for (const c of o.letters) c.T = c.due;
      for (const o of next?.words ?? []) for (const c of o.letters) c.from = Math.max(c.start, Math.min(free, c.T - 0.08)); // it does not fly over what is still sung
      for (const o of next?.words ?? []) o.from = Math.min(...o.letters.map((c) => c.from));
      if (next) next.from = Math.min(...next.words.map((o) => o.from));
      l.gone = Math.max(...l.words.map((w) => w.release));
    });
  }

  lay(l) {
    l.box = l.where ? l.where() : l.box;
    compose(l);
    const least = this.least ?? Math.max(26, Math.min(this.w, this.h) * 0.062); // smaller than this nobody reads it at arm's length
    for (let tries = 0; tries < 5; tries++) {
      const small = Math.min(...l.words.flatMap((w) => w.letters.map((c) => c.em)));
      if (small >= least) break; // its place is too narrow for it: it gets more, around the same middle
      const k = (least / small) * 1.05;
      const [w, h] = [Math.min(this.w * 0.92, l.box.w * k), Math.min(this.h * 0.6, l.box.h * k)];
      const [mx, my] = [l.box.x + l.box.w / 2, l.box.y + l.box.h / 2];
      l.box = { x: clamp(mx - w / 2, this.w * 0.04, this.w * 0.96 - w), y: clamp(my - h / 2, this.h * 0.05, this.h * 0.95 - h), w, h };
      compose(l);
    }
    l.middle = [l.box.x + l.box.w / 2, l.box.y + l.box.h / 2];
    for (const w of l.words) w.box = extent(w);
    // A word may grow while it is read, but only as far as it leaves the others and the edges of the screen alone.
    const most = (w, key) => (w.stay[key] ? Math.max(1, w.stay[key][0][0], w.stay[key][0][1]) : 1);
    const grown = (w) => {
      const [zoom, sx, sy, b] = [(w.grow * (most(w, 'zoom') - 1) + 1) * (w.grow ? 1.05 : 1), w.grow * (most(w, 'wide') - 1) + 1, w.grow * (most(w, 'stretch') - 1) + 1, w.box];
      const [mx, my, hw, hh] = [(b.x0 + b.x1) / 2, (b.y0 + b.y1) / 2, ((b.x1 - b.x0) / 2) * zoom * sx, ((b.y1 - b.y0) / 2) * zoom];
      return { x0: mx - hw, x1: mx + hw, y0: my + hh - hh * 2 * sy, y1: my + hh };
    };
    const over = (a, b) => Math.min(a.x1, b.x1) - Math.max(a.x0, b.x0) > 2 && Math.min(a.y1, b.y1) - Math.max(a.y0, b.y0) > 2;
    for (const w of l.words) w.grow = 1;
    for (const w of l.words) for (; w.grow > 0; w.grow = Math.max(0, w.grow - 0.1)) {
      const g = grown(w);
      if (g.x0 >= 0 && g.x1 <= this.w && g.y0 >= 0 && g.y1 <= this.h && !l.words.some((o) => o !== w && over(g, o.k < w.k ? grown(o) : o.box))) break;
    }
    for (const w of l.words) if (w.sign) { // and the drawing it becomes is as large as there is room
      const [mx, my, b] = [(w.box.x0 + w.box.x1) / 2, (w.box.y0 + w.box.y1) / 2, w.box];
      let size = Math.max(b.y1 - b.y0, (b.x1 - b.x0) * 0.6);
      const free = (s) => !l.words.some((o) => o !== w && over({ x0: mx - s / 2, x1: mx + s / 2, y0: my - s / 2, y1: my + s / 2 }, grown(o)));
      while (size > 30 && !free(size)) size *= 0.92;
      w.drawing = size;
    }
    for (const w of l.words) { // an echo never sounds over another word of its line
      const [gx, gy] = [num(w.stay, 'gap', 0), num(w.stay, 'gap', 0.8, 1)];
      w.echoes = !l.words.some((o) => o !== w && ((gy > 0.2 && o.box.y0 > w.box.y1 - 2) || (gy < -0.2 && o.box.y1 < w.box.y0 + 2)) && o.box.x0 < w.box.x1 && w.box.x0 < o.box.x1)
        && !l.words.some((o) => Math.abs(gx) > 0.05 && o !== w && (gx > 0 ? o.box.x0 >= w.box.x1 - 4 : o.box.x1 <= w.box.x0 + 4) && o.box.y0 < w.box.y1 && w.box.y0 < o.box.y1);
    }
  }

  drop(name) {
    this.lines.delete(name);
    this.order = (this.order ?? []).filter((l) => l.name !== name);
  }

  /** Another moment begins: the words that stand there now fall out of it, nothing is cut off. */
  clear() {
    const t = this.time ?? 0;
    const { world } = this;
    for (let i = 0; i < MOST; i++) if (this.body[i] && !this.behindTime) this.leave(i, t, true);
    for (const l of this.order ?? []) for (const w of l.words) for (const c of w.letters) {
      if (t < c.from || t >= w.release || c.glyph.slot < 0) continue;
      this.pose(l, w, c, null, t, POSE);
      const seed = l.seed + c.k;
      const b = { piece: c.glyph.whole[0], glyph: c.glyph, em: c.em, seed, t, dies: Infinity, gy: 1, color: this.colorOf(l, w), deep: POSE.deep, sx: POSE.sx, sy: POSE.sy, melt: POSE.melt, melts: POSE.melt, puff: POSE.puff, puffs: POSE.puff,
        weight: POSE.weight, weights: POSE.weight, line: POSE.line, fade: 0, bend: POSE.bend, yaw: POSE.yaw, yaws: 0, z: POSE.z };
      Object.assign(this.gone[this.next++ % MOST], { on: true, b, t, age: 0, x: POSE.x, y: POSE.y, a: POSE.a, vx: (chance(seed, 1) - 0.5) * 120, vy: -60 * chance(seed, 2), w: chance(seed, 3) - 0.5, fall: 0.5 });
    }
    world.clear();
    this.lines.clear();
    this.order = [];
    this.beats = null;
    this.again();
    this.tick = 0;
  }

  /** The world begins anew at the last section and is played up to now. */
  again() {
    this.world.clear();
    this.body.fill(null);
    this.behindTime = true;
    this.restart = true;
  }

  /** The beginning of the part of the song in which `t` lies: nothing older is lying about in it. */
  chapter(t) {
    const s = this.beats?.sections;
    if (!s?.length) return 0;
    let at = 0;
    for (const x of s) if (x <= t) at = x;
    return at;
  }

  // ---- time

  /** Moves everything to `t`, seconds of the song. `budget` is how many ms the world may take to catch up after a jump. */
  step(t, budget = 3) {
    this.time = t;
    const want = Math.floor(t / TICK + 1e-6);
    if (want < this.want - 1 || want > this.want + 150) this.again(); // a jump of the song, not a world that is catching up
    this.want = want;
    if (this.restart) {
      this.restart = false;
      this.tick = Math.max(0, Math.floor(this.chapter(t) / TICK) - 1);
      for (const l of this.lines.values()) for (const w of l.words) for (const c of w.letters) c.old = null;
    }
    const began = performance.now();
    let done = 0;
    while (this.tick < want && (done < 4 || performance.now() - began < budget)) {
      this.tick++;
      this.advance(this.tick * TICK, (this.tick - 1) * TICK);
      done++;
    }
    this.behindTime = this.tick < want - 2;
    this.cut(t);
    this.write(t);
    return this.count;
  }

  /** One tick of the world. */
  advance(t, was) {
    const { world } = this;
    const now = (x) => x > was && x <= t;
    const B = world.boxes;
    B.n = 0;
    if (this.beats) {
      if (this.beats.sections.some((s) => s > 0.1 && now(s))) this.sweep(t);
      const b = this.beats.beats;
      let k = this.beat ?? 0;
      if (k >= b.length || (b[k] ?? 0) > t) k = 0;
      while (k < b.length - 1 && b[k + 1] <= t) k++;
      if (this.beat !== k && now(b[k])) this.hop(k);
      this.beat = k;
    }
    for (const l of this.order ?? []) {
      if (l.from > t + 0.02) break;
      if (l.gone < was - 0.1) continue;
      for (const w of l.words) {
        if (t < w.from || t > w.release + TICK) continue;
        if (now(w.from) && word(w.come, 'from') === 'old') this.takeOld(l, w);
        if (now(w.release)) {
          this.release(l, w, w.release);
          continue;
        }
        if (now(w.T)) {
          const hit = num(w.come, 'hit', 0.3);
          const b = w.box;
          if (hit) world.shock((b.x0 + b.x1) / 2, b.y1, (b.x1 - b.x0) * 0.6 + this.w * 0.35, 520 * hit, 0, -160 * hit);
        }
        if (t < w.release) this.obstacle(l, w, t, was);
      }
    }
    const words = B.n;
    for (let k = 0; k < this.things.n && B.n < 24; k++) { // what stands in the scene is a rock, too
      const n = B.n++;
      const c = this.things.c;
      [B.x[n], B.y[n], B.w[n], B.h[n], B.vx[n], B.vy[n]] = [c[k * 4], c[k * 4 + 1], c[k * 4 + 2] * 0.82, c[k * 4 + 3] * 0.82, 0, 0]; // a picture never fills its corners
    }
    this.meetHer();
    for (let i = 0; i < MOST; i++) {
      const b = this.body[i];
      if (!b) continue;
      if (t > b.dies || world.y[i] > this.h + 700 || world.y[i] < -900 || world.x[i] < -900 || world.x[i] > this.w + 900) this.leave(i, t);
    }
    world.step(this.tick);
    for (let i = 0; i < MOST; i++) { // no debris stays on a word that is being read: what cannot get out of its way goes
      const b = this.body[i];
      if (!b) continue;
      let deep = false;
      for (let k = 0; k < words && !deep; k++) deep = Math.abs(world.x[i] - B.x[k]) < B.w[k] / 2 - 8 && Math.abs(world.y[i] - B.y[k]) < B.h[k] / 2 - 8;
      b.under = deep ? b.under + TICK : 0;
      if (b.under > 0.12) this.leave(i, t);
    }
  }

  /** A word that is being read is a rock for what lies about; it grows into its place, so that nothing is thrown. */
  obstacle(l, w, t, was) {
    const solid = num(w.come, 'solid') > 0;
    const grown = solid ? 1 : clamp((t - w.T + 0.16) / 0.16, 0, 1);
    const B = this.world.boxes;
    if (grown <= 0 || B.n >= 24) return;
    const k = B.n++;
    const b = w.box;
    const pad = w.letters[0].em * 0.05;
    let [dx, dy, vx, vy] = [0, 0, 0, 0];
    if (solid && t < w.T) {
      this.pose(l, w, w.letters[0], null, t, POSE);
      [dx, dy] = [POSE.x - w.letters[0].x, POSE.y - w.letters[0].y];
      this.pose(l, w, w.letters[0], null, was, POSE);
      [vx, vy] = [(dx + w.letters[0].x - POSE.x) / TICK, (dy + w.letters[0].y - POSE.y) / TICK];
    }
    B.x[k] = (b.x0 + b.x1) / 2 + dx;
    B.y[k] = (b.y0 + b.y1) / 2 + dy;
    B.w[k] = (b.x1 - b.x0 + pad * 2) * grown;
    B.h[k] = (b.y1 - b.y0 + pad * 2) * grown;
    B.vx[k] = clamp(vx, -3000, 3000);
    B.vy[k] = clamp(vy, -3000, 3000);
  }

  /** What lies about jumps with the music. */
  hop(k) {
    const { world, beats } = this;
    const down = beats.downbeats ? beats.downbeats.includes(k) : k % 4 === (beats.downbeatPhase || 0);
    const loud = beats.bass?.[Math.round(beats.beats[k] * beats.fps)] ?? 0.6;
    for (let i = 0; i < MOST; i++) {
      const b = this.body[i];
      if (!b || !b.hop || loud < 0.25) continue;
      const g = Math.sign(world.gy[i]) || 1;
      if (Math.abs(world.vy[i]) > 260 || !world.gy[i]) continue;
      const v = b.hop * loud * (down ? 420 : 170) * (0.6 + 0.8 * chance(b.seed, k));
      world.vy[i] -= g * v;
      world.w[i] += (chance(b.seed, k, 1) - 0.5) * v * 0.006;
      world.wake(i);
    }
  }

  /** The section is over: all that is left of it falls out of the picture. */
  sweep(t) {
    for (let i = 0; i < MOST; i++) if (this.body[i]) this.leave(i, t, true);
  }

  leave(i, t, all = false) {
    const b = this.body[i];
    const { world } = this;
    const g = this.gone[this.next++ % MOST];
    Object.assign(g, { on: true, b, t, age: 0, x: world.x[i], y: world.y[i], a: world.a[i], vx: world.vx[i], vy: world.vy[i], w: world.w[i], fall: all ? 1 : 0.15 });
    if (b.gy < 0) g.fall = -g.fall;
    this.body[i] = null;
    world.remove(i);
  }

  meetHer() {
    const { her, world } = this;
    const O = world.balls;
    O.n = Math.min(her.n, 8);
    for (let k = 0; k < O.n; k++) {
      const [x, y, r] = [her.c[k * 3], her.c[k * 3 + 1], her.c[k * 3 + 2]];
      const known = her.last[k * 3 + 2] > 0;
      O.vx[k] = known ? clamp((x - her.last[k * 3]) / TICK, -2600, 2600) : 0;
      O.vy[k] = known ? clamp((y - her.last[k * 3 + 1]) / TICK, -2600, 2600) : 0;
      O.x[k] = her.last[k * 3] = x;
      O.y[k] = her.last[k * 3 + 1] = y;
      O.r[k] = her.last[k * 3 + 2] = r;
    }
  }

  // ---- a word is made of what lies about

  takeOld(l, w) {
    const { world } = this;
    for (const c of w.letters) {
      let best = -1;
      let near = Infinity;
      for (let i = 0; i < MOST; i++) {
        const b = this.body[i];
        if (!b || b.piece.cut) continue;
        const d = Math.hypot(world.x[i] - c.x, world.y[i] - c.y) + Math.abs(b.em - c.em);
        if (d < near) [near, best] = [d, i];
      }
      if (best < 0) return;
      const b = this.body[best];
      c.old = { x: world.x[best], y: world.y[best], a: world.a[best], em: b.em, glyph: b.glyph };
      this.body[best] = null;
      world.remove(best);
    }
  }

  // ---- letting go

  piecesOf(l, w, c) {
    const each = word(w.go, 'each', 'letter');
    if (w.sign) return w.sign.whole;
    return each === 'jamo' ? c.glyph.parts : each === 'shard' ? c.glyph.broken(clamp(Math.round(num(w.go, 'cut', 5)), 2, 8), l.seed + c.k) : c.glyph.whole;
  }

  /** Cuts the letters that will soon go to pieces, one in a frame: all at once in the moment in which they go would take too long. */
  cut(t) {
    for (const l of this.order ?? []) {
      if (l.from > t + 0.02) return;
      for (const w of l.words) {
        if (w.release < t || w.release > t + 3 || w.cut >= w.letters.length) continue;
        w.cut = (w.cut ?? 0) + 1;
        this.piecesOf(l, w, w.letters[w.cut - 1]);
        return;
      }
    }
  }

  release(l, w, t) {
    const { world } = this;
    const go = w.go;
    for (const b of this.body) if (b && b.of !== l.name && !b.kept) b.dies = Math.min(b.dies, t + 0.9); // one line lies about, not a song
    if (num(go, 'door')) return; // see through()
    const each = word(go, 'each', 'letter');
    const s = Math.max(this.w, this.h);
    const g = [num(go, 'g', 0) * G, (go.g ? num(go, 'g', 1, 1) : 1) * G];
    const wind = [num(go, 'wind') * this.w, num(go, 'wind', 0, 1) * this.h];
    const push = [num(go, 'push') * this.w, num(go, 'push', 0, 1) * this.h];
    const burst = num(go, 'burst') * 900;
    const spin = num(go, 'spin') * 4;
    const b = w.box;
    const [mx, my] = [(b.x0 + b.x1) / 2, (b.y0 + b.y1) / 2];
    let pull = null;
    if (go.pull) {
      const to = word(go, 'pull');
      const at = to === 'her' ? [this.her.c[0] || this.w / 2, this.her.c[1] || this.h / 2] : to === 'word' ? [mx, my] : to === 'line' ? l.middle : [this.w / 2, this.h / 2];
      pull = to ? [...at, num(go, 'pull', 1, 1) * G * 0.6] : [num(go, 'pull') * this.w, num(go, 'pull', 0, 1) * this.h, num(go, 'pull', 1, 2) * G * 0.6];
    }
    let before = -1;
    for (const c of w.letters) {
      if (w.sign && c.k) break; // the drawing is one thing
      const glyph = w.sign ?? c.glyph;
      const list = this.piecesOf(l, w, c);
      this.pose(l, w, c, null, t - 1e-4, POSE);
      const em = w.sign ? POSE.em : c.em;
      const [cos, sin] = [Math.cos(POSE.a), Math.sin(POSE.a)];
      list.forEach((piece, n) => {
        this.room();
        const [ox, oy] = [(piece.px / 1000) * em * POSE.sx, (piece.py / 1000) * em * POSE.sy];
        const [x, y] = [POSE.x + ox * cos - oy * sin, POSE.y + ox * sin + oy * cos];
        const size = num(go, 'size', 1);
        const hulls = piece.hulls.map((h) => Array.from(h, (v, k) => (v / 1000) * em * size * (k % 2 ? POSE.sy : POSE.sx)));
        const i = world.add(hulls, x, y, POSE.a, { density: num(go, 'heavy', 1), bounce: num(go, 'bounce', 0.2), grip: num(go, 'grip', 0.5), drag: num(go, 'drag', 0.08), g, wind, pull, level: go.level ? num(go, 'level') * this.h : Infinity });
        if (i < 0) return;
        const seed = seedOf(l.name) + w.k * 97 + c.k * 13 + n;
        const [r1, r2, r3] = [chance(seed, 1) - 0.5, chance(seed, 2) - 0.5, chance(seed, 3) - 0.5];
        const [dx, dy] = [x - (each === 'shard' ? POSE.x * 0.6 + mx * 0.4 : mx), y - (each === 'shard' ? POSE.y * 0.6 + my * 0.4 : my)];
        const far = Math.hypot(dx, dy) || 1;
        world.vx[i] = push[0] * (1 + r1 * 0.4) + burst * (dx / far + r1 * 0.9);
        world.vy[i] = push[1] * (1 + r2 * 0.4) + burst * (dy / far + r2 * 0.9 - 0.25);
        world.w[i] = spin * r3 * 2 + burst * r3 * 0.008;
        this.body[i] = { piece, glyph, em: em * size, seed, t, dies: t + (num(go, 'clear') ? CLEAR : num(go, 'stay', 4.5)), of: l.name, kept: !!go.stay, clear: num(go, 'clear') > 0, gy: g[1], hop: num(go, 'hop', this.matter.hop), color: this.colorOf(l, w), deep: num(w.stay, 'deep', 1),
          sx: POSE.sx, sy: POSE.sy, melt: POSE.melt, melts: num(go, 'melt', POSE.melt), puff: POSE.puff, puffs: num(go, 'puff', POSE.puff * 0.5), weight: POSE.weight, weights: num(go, 'weight', POSE.weight),
          line: POSE.line, fade: num(go, 'fade'), bend: POSE.bend, yaw: POSE.yaw, yaws: num(go, 'yaw'), z: POSE.z, under: 0 };
        const tie = num(go, 'tie');
        if (tie && before >= 0) {
          world.tie[i] = before;
          world.tieLength[i] = Math.hypot(world.x[before] - x, world.y[before] - y) * (0.9 + tie * 0.3);
        }
        if (n === 0) before = i;
      });
    }
  }

  /** Room for one more: what has been lying there longest leaves. */
  room() {
    let [n, old] = [0, -1];
    for (let i = 0; i < MOST; i++) if (this.body[i]) {
      n++;
      if (old < 0 || this.body[i].t < this.body[old].t) old = i;
    }
    if (n >= this.cap && old >= 0) this.leave(old, this.tick * TICK);
  }

  // ---- where a letter is, as a formula of time

  /** The pose of a letter, or of one of its pieces, at `t` while it comes or stays; written into P. */
  pose(l, w, c, piece, t, P) {
    Object.assign(P, NONE);
    const [come, stay] = [w.come, w.stay];
    const em = c.em;
    P.x = c.x;
    P.y = c.y;
    P.a = c.turn;
    P.em = em;
    // While it is there.
    const T = c.T;
    if (t >= T - 0.001 || word(come, 'law') === 'grow') this.held(l, w, c, t, P);
    const fps = num(come, 'fps');
    const time = c.T - c.from;
    const t2 = fps ? Math.floor(t * fps) / fps : t;
    const u = clamp((t2 - c.from) / time, 0, 1);
    if (u >= 1) {
      const b = num(come, 'bounce');
      const s = t - T;
      if (b && s < 1.2 && word(come, 'law') === 'fall') { // it lands with weight
        const q = Math.exp(-s * 9) * b;
        const k = Math.sin(Math.min(Math.PI, s * 22)) * q;
        P.sy *= 1 - k * 0.34;
        P.sx *= 1 + k * 0.2;
        P.y += k * em * 0.13;
        if (s > Math.PI / 22) P.y -= Math.abs(Math.sin((s - Math.PI / 22) * 15)) * Math.exp(-(s - Math.PI / 22) * 9) * b * em * 0.16;
      }
      return;
    }
    // On its way.
    const own = piece ? l.seed + c.k * 31 + piece.channel * 7 + Math.round(piece.quad[0] * 50) : l.seed + c.k * 31;
    const seed = own + w.k * 1009;
    const law = word(come, 'law', 'glide');
    const r = [chance(seed, 1) - 0.5, chance(seed, 2) - 0.5, chance(seed, 3) - 0.5];
    const scatter = num(come, 'scatter');
    let [dx, dy] = [0, 0];
    const from = word(come, 'from');
    if (c.old) {
      dx = c.old.x - c.x;
      dy = c.old.y - c.y;
      P.a += (c.old.a % (Math.PI * 2)) * (1 - smooth(u));
      P.sx *= lerp(c.old.em / em, 1, smooth(u));
      P.sy *= lerp(c.old.em / em, 1, smooth(u));
      if (c.old.glyph.slot >= 0) {
        P.sign = c.old.glyph.slot;
        P.mix = 1 - smooth(u * 1.15);
      }
    } else if (EDGES[from]) {
      const [ex, ey] = EDGES[from];
      dx = Math.abs(ex) === 1 ? (ex < 0 ? -(l.box.x + l.box.w + em) : this.w - l.box.x + em) : ex * this.w;
      dy = Math.abs(ey) === 1 ? (ey < 0 ? -(c.y + em) : this.h - c.y + em) : ey * this.h;
    } else if (from === 'around') {
      const a = chance(seed, 4) * Math.PI * 2;
      const far = Math.max(this.w, this.h) * 0.62;
      dx = Math.cos(a) * far;
      dy = Math.sin(a) * far;
    } else if (from === 'centre' || from === 'center') [dx, dy] = [l.middle[0] - c.x, l.middle[1] - c.y];
    else if (from === 'her') [dx, dy] = [(this.her.c[0] || this.w / 2) - c.x, (this.her.c[1] || this.h * 0.8) - c.y];
    else if (come.from) [dx, dy] = [num(come, 'from') * this.w, num(come, 'from', 0, 1) * this.h];
    dx += r[0] * scatter * this.w * 1.6;
    dy += r[1] * scatter * this.h * 1.2;
    let [kx, ky] = [0, 0]; // how much of the way is still to go
    const left = 1 - u;
    if (law === 'fall') [kx, ky] = [left, 1 - u * u];
    else if (law === 'arc') {
      kx = left;
      ky = left;
      P.y -= 4 * u * left * (0.16 * this.h + Math.abs(dx) * 0.2);
    } else if (law === 'spring') kx = ky = Math.exp(-5.2 * u) * Math.cos(u * 10.5) * left ** 0.35;
    else if (law === 'pull') kx = ky = 1 - u ** 3.2;
    else if (law === 'snap') kx = ky = u < 0.72 ? 1 : 0;
    else kx = ky = left ** 3;
    if (law === 'spiral') {
      const a = left * Math.PI * 2 * (num(come, 'spin') || 1);
      [dx, dy] = [dx * Math.cos(a) - dy * Math.sin(a), dx * Math.sin(a) + dy * Math.cos(a)];
    }
    P.x += dx * kx;
    P.y += dy * ky;
    const e = law === 'fall' || law === 'pull' ? 1 - u ** 2 : left ** 2;
    P.a += num(come, 'spin') * Math.PI * 2 * e * (num(come, 'spread') || each(come) ? (r[2] > 0 ? 1 : -1) * (0.6 + Math.abs(r[2]) * 0.8) : 1);
    const size = lerp(1, num(come, 'size', 1), e);
    P.sx *= size * lerp(1, num(come, 'wide', 1), e);
    P.sy *= size * lerp(1, num(come, 'stretch', 1), e);
    P.yaw += num(come, 'yaw') * Math.PI * 2 * e * (r[1] > 0 ? 1 : -1);
    P.pitch += num(come, 'pitch') * Math.PI * 2 * e;
    P.z += num(come, 'far') * e;
    P.puff += num(come, 'puff') * e;
    P.melt = Math.max(P.melt, num(come, 'melt') * e);
    P.weight += num(come, 'weight') * e;
    P.twist += num(come, 'twist') * e;
    P.see = come.see ? lerp(num(come, 'see'), 1, Math.min(1, u * 1.4)) : Math.min(1, u * 6 + 0.001);
    if (num(come, 'wipe')) {
      P.wipe = u;
      P.see = 1;
    }
  }

  /** What a letter does while it can be read. */
  held(l, w, c, t, P) {
    const h = w.stay;
    const fps = num(h, 'fps');
    if (fps) t = Math.floor(t * fps) / fps;
    const u = clamp((t - w.T) / Math.max(0.25, Math.min(w.release, l.over ?? Infinity) - w.T), 0, 1);
    const grow = (key, or) => (h[key] ? lerp(h[key][0][0], h[key][0][1], smooth(u)) : or);
    const s = t - c.t; // since this very syllable is sung
    const hit = s < 0 ? 0 : Math.min(1, s / 0.03) * Math.exp(-s * 6.5);
    const beat = num(h, 'beat', 0) * this.pulse(t);
    const em = c.em;
    P.heat = hit;
    const room = (key) => 1 + (grow(key, 1) - 1) * (grow(key, 1) > 1 ? w.grow : 1);
    const zoom = room('zoom') * (1 + 0.05 * hit + beat);
    if (zoom !== 1) { // the word grows as one
      const [mx, my] = [(w.box.x0 + w.box.x1) / 2, (w.box.y0 + w.box.y1) / 2];
      P.x = mx + (P.x - mx) * (1 + (zoom - 1) * 0.5);
      P.y = my + (P.y - my) * (1 + (zoom - 1) * 0.5);
    }
    const [sx, sy] = [room('wide'), room('stretch')];
    P.sx = zoom * sx;
    P.sy = zoom * sy;
    if (sy !== 1) P.y -= ((sy - 1) * (c.glyph.y1 - c.glyph.y0) * em) / 2000; // it grows from its foot
    if (sx !== 1) P.x += (c.x - (w.box.x0 + w.box.x1) / 2) * (sx - 1);
    P.a += (grow('turn', 0) * Math.PI) / 180;
    P.lean = grow('lean', 0);
    P.bend = grow('bend', 0);
    P.twist = grow('twist', 0);
    P.melt = grow('melt', 0);
    P.puff = grow('puff', 0);
    P.weight = grow('weight', 0);
    P.yaw = grow('yaw', 0) * Math.PI * 2;
    P.pitch = grow('pitch', 0) * Math.PI * 2;
    P.line = grow('line', 0);
    P.glow = grow('glow', 0);
    P.deep = grow('deep', 1);
    P.merge = grow('merge', 0);
    if (P.merge) {
      P.l = w.letters[c.k - 1] ?? null;
      P.r = w.letters[c.k + 1] ?? null;
      P.c = c;
    }
    const wave = grow('wave', 0);
    if (wave) {
      const at = c.x * 0.011 - t * 3.1;
      P.y += Math.sin(at) * wave * em * 0.07; // less than the room between two rows
      P.a += Math.cos(at) * wave * 0.14;
      P.wave = wave * 0.5;
    }
    if (h.drift) {
      P.x += num(h, 'drift') * this.w * (t - w.T);
      P.y += num(h, 'drift', 0, 1) * this.h * (t - w.T);
    }
    const shake = grow('shake', 0);
    if (shake) {
      const n = Math.floor(t * 24);
      P.x += (chance(l.seed + c.k, n) - 0.5) * shake * em * 0.12;
      P.y += (chance(l.seed + c.k, n, 1) - 0.5) * shake * em * 0.12;
    }
    if (h.sway || h.hang) {
      const long = P.y + em; // it hangs from above the screen
      const a = ((num(h, 'sway', 5) * Math.PI) / 180) * Math.sin((t - w.T) * Math.sqrt(1900 / Math.max(260, long)) * 1.6 + w.k) * (0.35 + 0.65 * Math.exp(-(t - w.T) * 0.35));
      if (h.hang) {
        P.x -= Math.sin(a) * long * 0.35;
        P.a += a;
      } else P.a += a;
    }
    // Every later word that lands shakes those that stand already.
    if (word(w.come, 'law') === 'fall') for (const o of l.words) if (o.T > w.T && t > o.T && t < o.T + 0.5) {
      const q = t - o.T;
      P.y += Math.sin(q * 34) * Math.exp(-q * 10) * em * 0.045 * num(o.come, 'hit', 0.3);
    }
    if (w.sign && w.sign.slot >= 0) { // read, it turns into what it says
      const m = smooth((t - Math.max(w.end + 0.12, w.t + 0.7)) / 0.5);
      if (m > 0) {
        const [mx, my] = [(w.box.x0 + w.box.x1) / 2, (w.box.y0 + w.box.y1) / 2];
        const size = w.drawing / 0.86;
        P.mix = m;
        P.sign = w.sign.slot;
        P.x = lerp(P.x, mx, m);
        P.y = lerp(P.y, my, m);
        P.a *= 1 - m;
        const full = (size * w.sign.half) / (em * c.glyph.half);
        P.sx = lerp(P.sx, full, m);
        P.sy = lerp(P.sy, full, m);
        P.em = lerp(em, size, m);
        P.one = m;
      }
    }
  }

  pulse(t) {
    const b = this.beats?.beats;
    if (!b?.length) return 0;
    let [lo, hi] = [0, b.length - 1];
    while (lo < hi) {
      const m = (lo + hi + 1) >> 1;
      if (b[m] <= t) lo = m;
      else hi = m - 1;
    }
    return b[lo] <= t ? Math.min(1, (t - b[lo]) / 0.03) * Math.exp(-(t - b[lo]) * 6) : 0;
  }

  colorOf(l, w) {
    const { ink, ground, colors } = this.look;
    const c = w.color ?? l.color;
    const chosen = Array.isArray(c) ? c : c == null ? (this.matter.glows ? brightest(colors, ink) : ink) : colors[clamp(c - 1, 0, colors.length - 1)] ?? ink;
    return ((l.asks || l.quick) && Array.isArray(c)) || far(chosen, ground) ? chosen : ink; // what would drown in the ground gets the ink
  }

  // ---- for whoever draws

  /** All pieces as numbers: debris first, then the words. See ink.js for what each number is. */
  write(t) {
    this.count = 0;
    const part = clamp(t - this.tick * TICK, 0, TICK);
    const { world } = this;
    for (const g of this.gone) if (g.on) {
      const s = (g.age += clamp(t - (this.wrote ?? t), 0, 0.05)); // by the clock of the screen: the song may have begun anew
      if (s > 1.1) {
        g.on = false;
        continue;
      }
      this.debris(g.b, g.x + g.vx * s, g.y + g.vy * s + (g.fall * G * 1.3 * s * s) / 2, g.a + g.w * s, Math.max(t, g.b.t), 1 - smooth(s / 0.9));
    }
    this.wrote = t;
    if (!this.behindTime) for (let i = 0; i < MOST; i++) {
      const b = this.body[i];
      if (b) this.debris(b, world.x[i] + world.vx[i] * part, world.y[i] + world.vy[i] * part, world.a[i] + world.w[i] * part, t, 1);
    }
    this.behind = this.count;
    for (const l of this.order ?? []) {
      if (l.from > t) continue;
      if (l.gone + DOOR < t) continue;
      for (const w of l.words) if (t >= w.from) {
        if (t < w.release) this.wordAt(l, w, t);
        else if (t < w.release + DOOR && num(w.go, 'door')) this.through(l, w, t);
      }
    }
  }

  /** The eye flies through a word: the stroke of its middle letter grows over the whole picture, and behind it is the next scene. */
  through(l, w, t) {
    const u = (t - w.release) / DOOR;
    const c = w.letters[w.letters.length >> 1];
    const [ax, ay] = c.glyph.heart;
    const k = 1 + 70 * u ** 3.4;
    for (const o of k < 5 ? w.letters : [c]) {
      this.pose(l, w, o, null, w.release - 1e-3, POSE);
      const [px, py] = [c.x + ((ax - c.glyph.cx) / 1000) * c.em, c.y + ((ay - c.glyph.cy) / 1000) * c.em];
      const m = smooth(u * 1.4);
      POSE.x = lerp(px, this.w / 2, m) + (POSE.x - px) * k;
      POSE.y = lerp(py, this.h / 2, m) + (POSE.y - py) * k;
      POSE.sx *= k;
      POSE.sy *= k;
      POSE.heat = 0;
      POSE.deep = 0;
      POSE.merge = 0;
      POSE.see = 1 - smooth((u - 0.62) / 0.38);
      this.put(o.glyph, o.glyph.whole[0], POSE, o.em, this.colorOf(l, w), l.seed + o.k);
    }
  }

  wordAt(l, w, t) {
    const color = this.colorOf(l, w);
    const echo = w.echoes ? Math.round(num(w.stay, 'echo')) : 0;
    const kind = each(w.come);
    for (const c of w.letters) {
      if (l.waits && t < c.T) {
        this.pose(l, w, c, null, c.T, POSE);
        POSE.heat = 0;
        const asked = l.asks && w.color; // he is to sing it: it has to be plain where the voice is
        POSE.dim = (asked ? 0.12 : 0.25) * (1 - smooth((t - c.T + LEAD) / LEAD));
        POSE.see = (asked ? 0.75 : 0.85) * smooth((t - l.shown) / (l.quick || asked ? 0.12 : 0.6));
        this.put(c.glyph, c.glyph.whole[0], POSE, c.em, asked ? this.look.ink : color, l.seed + c.k);
        continue;
      }
      if (t < c.from) {
        const wait = num(w.come, 'wait');
        if (!wait) continue;
        this.pose(l, w, c, null, c.T, POSE);
        POSE.line = 1;
        POSE.see = wait * smooth((t - w.from) / 0.4);
        this.put(c.glyph, c.glyph.whole[0], POSE, c.em, color, l.seed + c.k);
        continue;
      }
      if (t < c.T && (kind === 'jamo' || kind === 'shard')) {
        for (const piece of kind === 'jamo' ? c.glyph.parts : c.glyph.broken(5, l.seed + c.k)) {
          this.pose(l, w, c, piece, t, POSE);
          const [ox, oy] = [(piece.px / 1000) * c.em, (piece.py / 1000) * c.em];
          const k = clamp((t - c.from) / Math.max(0.05, c.T - c.from), 0, 1);
          POSE.x += ox * lerp(0.6, 1, k) * POSE.sx;
          POSE.y += oy * lerp(0.6, 1, k) * POSE.sy;
          this.put(c.glyph, piece, POSE, c.em, color, l.seed + c.k);
        }
        continue;
      }
      this.pose(l, w, c, null, t, POSE);
      if (l.over) POSE.dim = 0.6 * smooth((t - l.over) / 1.4); // it stays behind, and steps back
      if (POSE.one > 0.999 && c.k) continue; // all of them have become one drawing
      if (echo && t > w.T) {
        const [gx, gy, see] = [num(w.stay, 'gap', 0), num(w.stay, 'gap', 0.8, 1), POSE.see];
        const { x, y, line } = POSE;
        for (let n = echo; n > 0; n--) {
          const open = smooth((t - w.T - n * 0.05) / 0.3);
          if (open <= 0) continue;
          POSE.x = x + gx * c.em * n * open;
          POSE.y = y + gy * c.em * n * open;
          POSE.line = 1;
          let her = 1e3; // not over her
          for (let k = 0; k < this.her.n; k++) if (this.her.c[k * 3 + 2] > 0) her = Math.min(her, Math.hypot(POSE.x - this.her.c[k * 3], POSE.y - this.her.c[k * 3 + 1]) - this.her.c[k * 3 + 2] - c.em * 0.5);
          POSE.see = see * open * 0.62 * (1 - n / (echo + 1.5)) * smooth(her / 60);
          this.put(c.glyph, c.glyph.whole[0], POSE, c.em, color, l.seed + c.k);
        }
        Object.assign(POSE, { x, y, line, see });
      }
      if (w.stay.hang && this.threads && t > w.from) this.thread(POSE, c, t < c.T ? (t - c.from) / (c.T - c.from) : 1, color);
      this.put(c.glyph, c.glyph.whole[0], POSE, c.em, color, l.seed + c.k);
    }
  }

  /** How much of the debris in a point has to go, because a new line is read there: all of it, a moment after the line has begun. */
  veil(x, y, reach, t) {
    let most = 0;
    for (const l of this.order ?? []) {
      const since = t - l.begins;
      if (since < -0.05) break;
      if (t > l.gone) continue;
      const open = smooth((since + 0.05) / 0.14);
      for (const w of l.words) {
        const b = w.box;
        const deep = Math.min(x - b.x0, b.x1 - x, y - b.y0, b.y1 - y) + reach;
        if (deep > 0) most = Math.max(most, open * smooth(deep / Math.min(24, reach)));
      }
    }
    return most;
  }

  debris(b, x, y, a, t, see) {
    see *= 1 - this.veil(x, y, b.em * 0.45 * Math.max(b.sx, b.sy) * (b.piece.cut ? 0.5 : 1), t);
    if (see <= 0.004) return;
    const P = POSE;
    Object.assign(P, NONE);
    const s = t - b.t;
    const k = 1 - Math.exp(-s * 1.6);
    P.x = x;
    P.y = y;
    P.a = a;
    P.sx = b.sx;
    P.sy = b.sy;
    P.melt = lerp(b.melt, b.melts, k);
    P.puff = lerp(b.puff, b.puffs, k);
    P.weight = lerp(b.weight, b.weights, k);
    P.line = b.line;
    P.bend = b.bend * (1 - k);
    P.yaw = b.yaw + b.yaws * s * 3;
    P.z = b.z - 14 * k; // behind what is being read
    P.see = b.clear ? see * smooth((b.dies - t) / CLEAR) : see * (1 - b.fade * smooth(s / 1.3)) * smooth((b.dies - t) / 0.6 + 0.02);
    P.heat = 0;
    P.dim = 0.8 * smooth(s / 0.6);
    P.deep = b.deep;
    this.put(b.glyph, b.piece, P, b.em, b.color, b.seed);
  }

  thread(P, c, open, color) {
    if (this.count >= PIECES) return;
    const top = P.y - ((c.glyph.cy - c.glyph.y0) / 1000) * c.em * P.sy;
    const [dx, dy] = [Math.sin(P.a) * (top + 60), top + 60];
    const o = this.count++ * SIZE;
    const q = this.pieces;
    q.fill(0, o, o + SIZE);
    q[o] = P.x + Math.sin(P.a) * (P.y - top) + dx / 2;
    q[o + 1] = top - dy / 2;
    q[o + 2] = -2;
    q[o + 3] = -Math.atan2(dx, dy) * -1;
    q[o + 4] = 1.6;
    q[o + 5] = Math.hypot(dx, dy);
    q[o + 7] = -1; // no letter: a plain strip
    q.set([0, 0, 1, 0, 1, 1, 0, 1], o + 8);
    q.set([color[0], color[1], color[2], 0.55 * Math.min(1, open * 3)], o + 16);
    q[o + 26] = 1;
  }

  put(glyph, piece, P, em, color, seed) {
    if (this.count >= PIECES || glyph.slot < 0 || P.see <= 0.004) return;
    const cell = (2 * glyph.half * em) / 1000;
    const reach = cell * 0.75 * Math.max(P.sx, P.sy);
    if (P.x < -reach || P.x > this.w + reach || P.y < -reach || P.y > this.h + reach) return;
    const o = this.count++ * SIZE;
    const q = this.pieces;
    q[o] = P.x; q[o + 1] = P.y; q[o + 2] = P.z; q[o + 3] = P.a;
    q[o + 4] = cell * P.sx; q[o + 5] = cell * P.sy; q[o + 6] = P.lean; q[o + 7] = glyph.slot;
    for (let k = 0; k < 8; k++) q[o + 8 + k] = piece.quad[k];
    q[o + 16] = color[0]; q[o + 17] = color[1]; q[o + 18] = color[2]; q[o + 19] = P.see * this.there;
    q[o + 20] = P.bend; q[o + 21] = P.twist; q[o + 22] = P.melt; q[o + 23] = P.puff;
    q[o + 24] = P.weight; q[o + 25] = P.line; q[o + 26] = P.wipe; q[o + 27] = P.heat;
    q[o + 28] = P.sign; q[o + 29] = P.mix; q[o + 30] = (seed % 997) / 997; q[o + 31] = piece.channel + (piece.cut ? 4 : 0);
    q[o + 32] = P.yaw; q[o + 33] = P.pitch; q[o + 34] = P.wave; q[o + 35] = P.glow;
    q[o + 36] = (2 * glyph.half) / 1000; q[o + 37] = P.dim; q[o + 38] = P.deep; q[o + 39] = em;
    q[o + 40] = q[o + 44] = -1;
    if (P.merge && !P.mix) { // drops that touch become one: each letter knows the one on either side
      if (P.l && P.l.glyph.slot >= 0 && this.time >= P.l.T) beside(q, o + 40, P.c, P.l, P.merge);
      if (P.r && P.r.glyph.slot >= 0 && this.time >= P.r.T) beside(q, o + 44, P.c, P.r, P.merge);
    }
  }

  // ---- for Velody and for whoever measures

  /** The words that can be read now, as rectangles. */
  words(t, ahead = 0) {
    const out = [];
    for (const l of this.order ?? []) for (const w of l.words) if (t + ahead >= w.T - 0.05 && t < w.release) out.push({ line: l.name, text: w.text, x: w.box.x0, y: w.box.y0, w: w.box.x1 - w.box.x0, h: w.box.y1 - w.box.y0, t: w.t, end: w.end });
    return out;
  }

  /** The top of the word nearest to a point: somewhere to sit. */
  seat(x, y, t) {
    let best = null;
    for (const w of this.words(t)) {
      const d = Math.hypot(clamp(x, w.x, w.x + w.w) - x, w.y - y);
      if (!best || d < best.d) best = { d, x: clamp(x, w.x, w.x + w.w), y: w.y, w: w.w };
    }
    return best;
  }

  /** The letter nearest to a point among those that lie about. */
  loose(x, y) {
    let best = null;
    for (let i = 0; i < MOST; i++) if (this.body[i]) {
      const d = Math.hypot(this.world.x[i] - x, this.world.y[i] - y);
      if (!best || d < best.d) best = { d, id: i, x: this.world.x[i], y: this.world.y[i], r: this.world.reach[i] };
    }
    return best;
  }

  kick(id, vx, vy) {
    if (!this.body[id]) return;
    this.world.wake(id);
    this.world.vx[id] += vx;
    this.world.vy[id] += vy;
    this.world.w[id] += vx * 0.006;
  }

  /** A number for the state of the whole world; two worlds with the same one are the same. */
  mark() {
    let h = 17;
    for (let i = 0; i < MOST; i++) if (this.body[i]) h = (Math.imul(h, 31) + Math.round(this.world.x[i] * 100) + Math.round(this.world.y[i] * 100) * 7 + Math.round(this.world.a[i] * 1000) * 13) | 0;
    return h;
  }
}
/** Where another letter of the same word lies in this one's field: its layer, how far away it is in its own field, and how large. */
function beside(q, at, c, o, k) {
  const own = (2 * c.glyph.half * c.em) / 1000;
  const other = (2 * o.glyph.half * o.em) / 1000;
  const [dx, dy, cos, sin] = [c.x - o.x, c.y - o.y, Math.cos(c.turn), Math.sin(c.turn)];
  q[at] = o.glyph.slot + 0.98 * k * 0.5; // the part behind the point is how much they flow together
  q[at + 1] = (dx * cos + dy * sin) / other;
  q[at + 2] = (dy * cos - dx * sin) / other;
  q[at + 3] = own / other;
}
const each = (come) => word(come, 'each', 'letter');
