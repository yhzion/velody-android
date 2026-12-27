// Brings letters onto the stage: gets their shapes ready ahead of time, lets type.js move them and ink.js draw them. `Case` keeps the shapes on
// a graphics card, whoever draws with them; `Letters` are those of an answer, on a canvas of their own over the page. Those of a song stand in
// its space (verses.js).
import { makeFields, LAYERS } from './field.js';
import { Ink, MATTERS } from './ink.js';
import { Glyph, Type } from './type.js';
export { ready } from './core.js';

const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
export const HEAVY = [1, 1, 1, 0.7, 0.5, 0, 0]; // by the step of the page's budget: how much of the matter is worked out
const FINE = [2, 2, 2, 1.75, 1.5, 1.25, 1]; // pixels of the surface for one of the page, at most
const LOOSE = [30, 30, 30, 26, 20, 14, 8]; // letters that may lie about

/** The view in which one unit is one pixel of the page at z = 0. */
export function viewOf(w, h, far = 1.35, out = new Float32Array(16)) {
  const d = Math.max(w, h) * far;
  const [n, f] = [d * 0.05, d * 4];
  // x and y to -1..1 with y down; w = 1 at z = 0 and shrinks towards the eye
  out.set([2 / w, 0, 0, 0, 0, -2 / h, 0, 0, 0, 0, -((f + n) / (f - n)) / d, -1 / d, -1, 1, ((f + n) / (f - n)) - (2 * f * n) / ((f - n) * d), 1]);
  return { view: out, eye: [w / 2, h / 2, d] };
}

/** The letters of one graphics card. */
export class Case {
  constructor(gl, layers = LAYERS) {
    this.gl = gl;
    this.types = []; // whoever moves letters of this case
    this.shapes = new Map(); // font -> letter -> Glyph
    this.slots = Array(layers).fill(null); // glyph in each layer
    this.used = new Float64Array(layers);
    this.fresh = []; // fields that wait for a quiet moment to be sent to the graphics card
    this.jobs = new Map();
    this.serial = 0;
    this.make = makeFields((id, f) => {
      const g = this.jobs.get(id);
      this.jobs.delete(id);
      if (g && g.slot === -2) this.fresh.push([g, f]);
    });
    this.waiting = []; // lines whose letters are not all known yet
    this.step = 0;
    this.time = 0;
    if (gl) this.revive();
  }

  get able() {
    return !!this.ink;
  }

  revive() {
    try {
      this.ink = new Ink(this.gl, this.slots.length);
      this.ink.matter(this.kind ?? 'paper');
    } catch (e) {
      console.warn('letters', e);
      this.ink = null;
      return;
    }
    for (const g of this.slots) if (g) g.slot = -1;
    this.slots.fill(null);
  }

  // ---- what comes from the server

  /** {font, glyphs: {letter: shape}} */
  learn({ font, glyphs }) {
    if (!this.shapes.has(font)) this.shapes.set(font, new Map());
    const known = this.shapes.get(font);
    for (const [c, shape] of Object.entries(glyphs)) if (!known.has(c)) known.set(c, new Glyph(c, shape));
    for (const w of this.waiting.splice(0)) this.line(...w);
  }

  // ---- shapes on the graphics card, before they are needed

  /** Asks for the fields of what comes in the next seconds and sends one finished field a frame to the card. */
  prepare(t) {
    for (const type of this.types) for (const l of type.order ?? []) {
      if (l.from > t + 7 || l.gone < t) continue;
      for (const w of l.words) {
        if (w.release < t) continue;
        for (const c of w.letters) this.want(c.glyph, Math.max(t, w.from));
        if (w.sign) this.want(w.sign, Math.max(t, w.end));
      }
    }
    this.fresh.sort((a, b) => a[0].wanted - b[0].wanted); // the first to be sung goes first
    for (let k = 0; this.fresh.length && (!k || (k < 6 && this.fresh[0][0].wanted < t + 0.5)); k++) {
      const [g, f] = this.fresh[0];
      const slot = this.layerFor(g, t);
      if (slot < 0) return; // it waits until one is free
      this.fresh.shift();
      if (this.slots[slot]) this.slots[slot].slot = -1;
      this.ink.glyph(slot, f);
      this.slots[slot] = g;
      g.slot = slot;
      this.used[slot] = g.wanted;
    }
  }

  /** A layer for a letter: a free one, one that nobody uses any more, that of some debris, or of a letter that is needed much later. */
  layerFor(g, t) {
    let best = -1;
    let least = Infinity;
    const lying = new Set(this.types.flatMap((y) => y.body.map((b) => b?.glyph.slot).concat(y.gone.map((d) => (d.on ? d.b.glyph.slot : -1)))));
    for (let i = 0; i < this.slots.length; i++) {
      if (!this.slots[i]) return i;
      const when = this.used[i];
      const cost = when < t - 0.2 ? (lying.has(i) ? 1e6 : 0) + when : when > g.wanted + 1.5 ? 3e6 - when : Infinity;
      if (cost < least) [least, best] = [cost, i];
    }
    return best;
  }

  want(g, when) {
    if (g.asked !== this.time) g.wanted = when; // the soonest of all places where it stands
    else g.wanted = Math.min(g.wanted, when);
    g.asked = this.time;
    if (g.slot >= 0) this.used[g.slot] = g.wanted;
    if (g.slot !== -1) return;
    g.slot = -2; // on its way
    const id = ++this.serial;
    this.jobs.set(id, g);
    this.make({ id, shape: g.shape, cx: g.cx, cy: g.cy, half: g.half });
  }
}

/** The great words of an answer, over the page. */
export class Letters extends Case {
  constructor(canvas) {
    super(canvas.getContext('webgl2', { alpha: true, antialias: false, depth: false, stencil: false, powerPreference: 'high-performance' }));
    this.canvas = canvas;
    canvas.addEventListener('webglcontextlost', (e) => {
      e.preventDefault();
      this.ink = null;
      canvas.style.visibility = 'hidden'; // what has lost its graphics is painted white, over everything beneath it
    });
    canvas.addEventListener('webglcontextrestored', () => {
      this.revive();
      canvas.style.visibility = '';
    });
    this.type = new Type();
    this.types = [this.type];
    this.room = { w: 400, h: 800, floor: 800, safe: { x: 0, y: 0, w: 400, h: 800 }, dpr: 1 };
    this.view = null;
    this.colors = new Float32Array(15);
  }

  /** A line as plain data, see spell.js, with the times of its words: {words: [{t, end, chars}], until}. False when it cannot be drawn. */
  line(name, cue, at) {
    if (!this.ink) return false;
    const known = this.shapes.get(cue.font);
    if (!known || cue.words.some((w) => [...w.text].some((c) => !known.has(c)))) {
      this.waiting = this.waiting.filter((w) => w[0] !== name).concat([[name, cue, at]]);
      return true;
    }
    if (MATTERS.includes(cue.matter) && cue.matter !== this.kind) {
      this.kind = cue.matter;
      this.ink.matter(cue.matter);
      this.type.matter.glows = cue.matter === 'neon';
    }
    const words = cue.words.map((w, k) => ({ ...w, t: at.words[k].t, end: at.words[k].end, letters: [...w.text].map((c, i) => ({ glyph: known.get(c), t: at.words[k].chars[i] ?? at.words[k].t })) }));
    this.type.line({ ...cue, name, words, until: at.until, rows: cue.rows?.map((r) => r.map((k) => words[k])) ?? null, where: () => this.box(cue.place) });
    return true;
  }

  /** "x y w h" in fractions of the safe part of the screen, in px. */
  box(place) {
    const s = this.room.safe;
    const n = (place ?? '').trim().split(/[\s,]+/).map(Number);
    if (n.length !== 4 || !n.every(Number.isFinite)) return { ...s };
    const [x, y] = [clamp(n[0], 0, 0.95), clamp(n[1], 0, 0.95)];
    return { x: s.x + x * s.w, y: s.y + y * s.h, w: clamp(n[2], 0.05, 1 - x) * s.w, h: clamp(n[3], 0.03, 1 - y) * s.h };
  }

  /** How large the picture is: {w, h, floor, safe: {x, y, w, h}, dpr}. */
  size(room) {
    this.room = room;
    this.type.size(room.w, room.h, room.floor);
    for (const l of this.type.lines.values()) this.type.lay(l);
    if (this.type.order) this.type.makeRoom();
  }

  /** The colours of the scene: {ink, ground, colors}, each three numbers from 0 to 1. */
  light(look) {
    Object.assign(this.type.look, look);
  }

  music(beats) {
    this.type.music(beats);
  }

  drop(name) {
    this.type.drop(name);
    this.waiting = this.waiting.filter((w) => w[0] !== name);
  }

  clear() {
    this.type.clear();
    this.waiting = [];
  }

  // ---- every frame

  /** Works out this frame; `t` is the song's time, `step` that of the page's budget, `her` circles x, y, r of Velody in a flat list,
   *  `things` the boxes of what stands in the scene: middle x, y, width, height. */
  move(t, step, her = null, count = 0, things = null, standing = 0) {
    const { type } = this;
    type.things.n = standing;
    if (standing) type.things.c.set(things.subarray(0, standing * 4));
    type.cap = LOOSE[step];
    type.her.n = count;
    if (count) type.her.c.set(her.subarray(0, count * 3));
    this.step = step;
    this.time = t;
    this.prepare(t);
    return type.step(t);
  }

  draw() {
    const { type, ink, canvas, gl } = this;
    if (!ink) return;
    const n = type.count;
    if (!n && !this.shown) return;
    this.shown = n > 0;
    const k = Math.min(this.room.dpr, FINE[this.step]);
    const [w, h] = [Math.round(type.w * k), Math.round(type.h * k)];
    if (canvas.width !== w || canvas.height !== h) Object.assign(canvas, { width: w, height: h });
    gl.viewport(0, 0, w, h);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    if (!n) return;
    const s = `${type.w} ${type.h}`;
    if (this.seen !== s) {
      this.seen = s;
      this.view = viewOf(type.w, type.h);
    }
    const { ink: color, ground, colors } = type.look;
    for (let k = 0; k < 5; k++) this.colors.set(colors[k] ?? color, k * 3);
    const { view, eye } = this.view;
    ink.draw(type.pieces, n, { behind: type.behind, view, eye, light: [type.w * (0.3 + 0.1 * Math.sin(this.time * 0.23)), type.h * 0.06, type.h * 0.55], time: this.time, ink: color, ground, colors: this.colors, rich: HEAVY[this.step], shadows: this.step < 5 });
  }
}
