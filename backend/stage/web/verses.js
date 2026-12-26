// The lines of a song as things in its space. Every line stands on a board that way.js has found a place for: a plane of its own with type.js at
// work on it, so its letters can fall, collide and melt there, down to the ground of the place. Lines that have been sung stay behind.
import { chance } from './forms.js';
import { Case, HEAVY } from './letters.js';
import { MATTERS } from './ink.js';
import { sungAt } from './spell.js';
import { SIZE, Type } from './type.js';
import { mul } from './space.js';

const WIDE = 900; // px of a board
const MARGIN = 0.55; // of its width on either side, for what flies and falls
const AHEAD = 6; // s before a line may be seen it is laid
const SHEETS = 9; // lines that can stand at once
const LETTERS = 128; // on the graphics card
const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
const smooth = (t) => (t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t));

const SPOTS = [[1, 0.8, 0.22], [0.34, 0.1, 0.62]]; // where a place has only one colour: the light of a follow spot, and what is left of it by day
/** The colour, of those of a place, that is told best from its letters and can be read before its air. */
function apart({ ink, hazy }, colors) {
  const all = [...colors, ...colors.flatMap((c) => [c.map((v) => v * 0.72), c.map((v) => v * 0.5), c.map((v) => 1 - (1 - v) * 0.45)]), ...SPOTS];
  const shine = (c) => lum(c) ** 2.2 + 0.05;
  const clear = (c) => Math.max(shine(c), shine(hazy)) / Math.min(shine(c), shine(hazy));
  const worth = (c) => 1.8 * Math.min(1, (clear(c) - 1) / 4) + Math.min(1, Math.hypot(...c.map((v, k) => v - ink[k])) / 0.7) + 0.6 * (Math.max(...c) - Math.min(...c));
  return all.reduce((a, b) => (worth(b) > worth(a) ? b : a));
}
const lum = (c) => c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11;

export class Verses extends Case {
  constructor(gl) {
    super(gl, LETTERS);
    this.cues = new Map(); // line number -> {cue, korean}
    this.sheets = [];
    this.spare = [];
    this.colors = new Float32Array(15);
    this.matrix = new Float32Array(16);
    this.whole = new Float32Array(16);
    this.fallen = new Float32Array(16);
  }

  clear() {
    this.cues.clear();
    for (const s of this.sheets.splice(0)) this.drop(s);
    this.waiting = [];
  }

  /** The words of a line, or its Korean: plain data, see spell.js. The same line again replaces what is known of it, unless it is being sung. */
  tell(n, cue, korean = false) {
    const c = this.cues.get(n) ?? {};
    c[korean ? 'korean' : 'cue'] = cue.words.length ? cue : null;
    this.cues.set(n, c);
    if (MATTERS.includes(cue.matter) && cue.matter !== this.kind && !korean) this.ink?.matter((this.kind = cue.matter));
    for (const s of this.sheets) if (s.board.n === n) s.stale = true;
    if (!c.cue) for (const s of this.sheets.filter((q) => q.board.n === n)) this.drop(this.sheets.splice(this.sheets.indexOf(s), 1)[0]);
  }

  line() {} // the case calls it for lines that wait for shapes; here every line is looked at anew in every frame

  knows(cue) {
    const known = this.shapes.get(cue.font);
    return known && cue.words.every((w) => [...w.text].every((c) => known.has(c))) ? known : null;
  }

  // ---------------------------------------------------------------- laying a line on its board

  sheet(board, lyrics, t) {
    const said = this.cues.get(board.n);
    const at = lyrics.findIndex((l) => l.n === board.n);
    if (!said?.cue || at < 0 || !this.knows(said.cue)) return null;
    let s = this.sheets.find((q) => q.board.n === board.n);
    if (!s) {
      if (this.sheets.length >= SHEETS) { // the one that has been behind the longest goes
        const old = this.sheets.reduce((a, b) => (b.board.t1 < a.board.t1 ? b : a));
        if (old.board.t1 > t - 1) return null;
        this.sheets.splice(this.sheets.indexOf(old), 1);
        this.drop(old);
      }
      s = { type: this.spare.pop() ?? new Type(), seen: false };
      this.types.push(s.type);
      this.sheets.push(s);
    }
    Object.assign(s, { board, stale: false, asleep: false });
    const { type } = s;
    const k = (s.k = board.w / WIDE); // m in a px
    const f = board.fit;
    const W = WIDE * (1 + 2 * MARGIN);
    const H = (board.y0 + board.h * 1.7 + 1) / k;
    Object.assign(s, { W, H });
    type.clear();
    type.gone.forEach((g) => (g.on = false));
    type.least = 0;
    type.threads = false;
    type.size(W, H, H);
    type.music({ ...this.beats, sections: [Math.max(0, board.shown - AHEAD - 2)] }); // the world of a board begins with it, and nothing is swept away
    const w = board.scene.weather; // letters are of the colours of the scene in which they stand
    const [back, front] = [lum(w.hazy), lum(w.ink)];
    const colors = w.colors.map((c) => ((lum(c) - back) * Math.sign(front - back) > 0.2 ? c : w.ink)); // a colour in which nothing could be read before this air is none for words
    Object.assign(type.look, { ink: w.ink, ground: w.hazy.map((c) => c * 0.5), colors });
    type.matter.glows = this.kind === 'neon';
    const align = board.on === 'hang' ? 'top' : board.on === 'wall' || board.on === 'wrap' ? 'center' : 'bottom';
    const [bw, bh] = [WIDE * f, (board.h / k) * f];
    const box = { x: (W - bw) / 2, y: H - (board.y0 + board.h * (board.on === 'hang' ? 1 : board.on === 'wall' || board.on === 'wrap' ? 0.5 + f / 2 : f)) / k, w: bw, h: bh };
    const put = (name, cue, area, how, times) => {
      const known = this.knows(cue);
      if (!known) return;
      const words = cue.words.map((w, i) => ({ ...w, t: times.words[i].t, end: times.words[i].end, letters: [...w.text].map((c, j) => ({ glyph: known.get(c), t: times.words[i].chars[j] ?? times.words[i].t })) }));
      type.line({ ...cue, ...how, name, words, until: times.until, rows: cue.rows?.map((r) => r.map((i) => words[i])) ?? null, box: area });
    };
    const line = lyrics[at];
    let own = said.cue;
    if (board.call || board.asks) { // what she calls, and what he is to sing, has a colour that nothing else in this place has
      const c = apart(w, w.colors);
      own = { ...own, color: board.call ? c : own.color, words: own.words.map((q) => (q.color ? { ...q, color: c } : q)) };
    }
    const falls = !!own.out; // it goes when it has been sung; the others stand there for good
    const korean = said.korean && this.knows(said.korean) ? said.korean : null;
    const foot = korean ? Math.min(bh * 0.2, WIDE * 0.085) : 0;
    const times = sungAt(line, null, own.words.map((w) => w.text), Infinity);
    times.until = falls ? Math.max(...times.words.flatMap((w) => w.chars)) + 0.8 : Infinity; // no letter leaves before the voice has left it
    const align2 = ['center', align];
    const air = board.h < board.whole.h * 0.99 ? bh * 0.04 : 0; // between lines that stand together
    const area = { ...box, y: box.y + air, h: bh - foot * 1.25 - 2 * air };
    put('line', { ...own, in: '', align: align2 }, area, { waits: true, shown: board.shown, over: falls ? undefined : board.t1 + 0.3, asks: board.asks, quick: board.call }, times);
    if (korean) put('korean', { ...korean, align: ['center', 'center'], in: '', hold: '', out: '' }, { x: box.x, y: box.y + bh - foot, w: bw, h: foot }, { waits: true, shown: board.shown, over: board.t1 + 0.3 }, { until: Infinity, words: korean.words.map(() => ({ t: line.t, end: line.end, chars: [line.t] })) });
    for (const l of type.lines.values()) { // where the words really are, for the lamp, for her and for whoever measures
      if (l.name !== 'line') continue;
      const b = l.words.map((w) => w.box);
      s.ink = { x0: Math.min(...b.map((q) => q.x0)), x1: Math.max(...b.map((q) => q.x1)), y0: Math.min(...b.map((q) => q.y0)), y1: Math.max(...b.map((q) => q.y1)) };
    }
    s.falls = falls;
    s.moves = /wave|drift|sway|hang|shake|beat|float|echo/.test(`${own.hold}`) || own.words.some((w) => w.hold);
    // from px of the board to m of the place: x to the reader's right, y down, z towards him
    const [n, r] = [[Math.cos(board.facing), Math.sin(board.facing)], [Math.sin(board.facing), -Math.cos(board.facing)]];
    s.n = n;
    s.r = r;
    s.model = new Float32Array([r[0] * k, 0, r[1] * k, 0, 0, -k, 0, 0, n[0] * k, 0, n[1] * k, 0, board.x - (r[0] * W * k) / 2, H * k, board.z - (r[1] * W * k) / 2, 1]);
    s.bend = board.curve ? [W / 2, board.curve * k] : [0, 0];
    const reach = (W * k) / 2;
    s.box = [board.x - reach, 0, board.z - reach, board.x + reach, H * k, board.z + reach];
    return s;
  }

  drop(s) {
    this.types.splice(this.types.indexOf(s.type), 1);
    s.type.clear();
    s.type.gone.forEach((g) => (g.on = false));
    if (this.spare.length < 3) this.spare.push(s.type);
  }

  // ---------------------------------------------------------------- every frame

  /** Works out this frame. `boards` of the scenes that are near; `camera(scene)` gives the layer in which a scene is drawn, `hers(scene)` {x, y, z, r} in it. */
  move(t, step, boards, lyrics, camera, hers, space) {
    this.time = t;
    this.step = step;
    let laid = false;
    for (const b of boards) {
      if (b.shown - AHEAD > t) break;
      if (b.till < t) continue;
      const s = this.sheets.find((q) => q.board.n === b.n);
      if (s && s.board === b && !s.stale) continue;
      if (!s && b.t1 < t - (camera(b.scene) ? 14 : 1)) continue; // sung long before one was wound to here, or in a scene that is behind: it is not laid again
      if (s?.stale && t > b.t0 - 0.1 && t < b.t1) continue;
      if (!laid) laid = !!this.sheet(b, lyrics, t); // one in a frame; one that can not be laid yet keeps none waiting
    }
    for (let i = this.sheets.length - 1; i >= 0; i--) {
      const s = this.sheets[i];
      const { board: b, type } = s;
      if (t < b.shown - AHEAD - 2 || t > b.till + 0.5) {
        this.sheets.splice(i, 1);
        this.drop(s);
        continue;
      }
      const there = smooth((b.till - t) / 0.3);
      const layer = camera(b.scene);
      if (!layer) {
        s.shown = false;
        if (t > b.t1 + 1) {
          this.sheets.splice(i, 1);
          this.drop(s);
        }
        continue;
      }
      const { eye } = layer.cam;
      s.far = Math.hypot(eye[0] - b.x, eye[2] - b.z);
      const her = hers(b.scene);
      s.shown = t >= b.shown - 0.02 && there > 0.01 && space.inSight(layer, s.box);
      for (const l of type.lines.values()) for (const w of l.words) for (const c of w.letters) this.want(c.glyph, t < b.shown ? b.shown : t);
      if (!s.shown && t > b.t1 + 1 && !s.falls) continue;
      if (type.there !== there) s.asleep = false;
      type.there = there;
      if (s.asleep) continue;
      type.her.n = 0;
      if (her) { // she can kick what lies in front of her
        const side = (her.x - b.x) * s.n[0] + (her.z - b.z) * s.n[1];
        if (Math.abs(side) < her.r * 1.4) {
          type.her.n = 1;
          type.her.c[0] = s.W / 2 + ((her.x - b.x) * s.r[0] + (her.z - b.z) * s.r[1]) / s.k;
          type.her.c[1] = s.H - her.y / s.k;
          type.her.c[2] = Math.sqrt(her.r ** 2 - Math.min(side ** 2, her.r ** 2 * 0.9)) / s.k;
        }
      }
      type.step(t);
      if (b.scatter && b.scatter.deep) this.strew(s, t);
      s.asleep = !s.falls && !s.moves && !b.scatter && t > b.t1 + 2.2 && there === 1 && [...type.lines.values()].every((l) => l.words.every((w) => w.letters.every((c) => c.glyph.slot >= 0)));
    }
    this.prepare(t);
    this.sheets.sort((a, b) => b.far - a.far);
  }

  /** The letters of a line hang at different depths, each on the ray from one single point through its place, and as much larger as it is farther: from
   *  there they are the line, from everywhere else a cloud of letters. When the camera has been there they come together. Before a wall the point is a
   *  lamp: what hangs in its light is the cloud, what falls on the wall is the line. */
  strew(s, t) {
    const { board: b, type } = s;
    const { eye, deep } = b.scatter;
    const wall = b.on === 'shadow';
    const k = wall ? 1 : 1 - smooth((t - b.t0 + 0.7) / 0.8); // they are the line when the voice comes
    const [dx, dz] = [eye[0] - b.x, eye[2] - b.z];
    const e = [s.W / 2 + (dx * s.r[0] + dz * s.r[1]) / s.k, s.H - eye[1] / s.k, (dx * s.n[0] + dz * s.n[1]) / s.k];
    const from = type.pieces;
    const to = wall ? (s.cloud ??= new Float32Array(from.length)) : from;
    const n = type.count * SIZE;
    if (wall) to.set(from.subarray(0, n));
    for (let i = 0, o = 0; o < n; i++, o += SIZE) {
      const c = chance(type.pieces[o + 30] * 997 + i, b.n, 3);
      const d = 1 + k * deep * (wall ? -0.9 - 0.9 * c : c * 2 - 1.05);
      for (let q = 0; q < 3; q++) to[o + q] = e[q] + (from[o + q] - e[q]) * d;
      for (const q of [4, 5, 39]) to[o + q] = from[o + q] * d;
      to[o + 32] = from[o + 32] + (wall ? (c - 0.5) * 2 : 0);
    }
  }

  /** Draws one line into the picture that is bound. */
  draw(s, layer, view, flip) {
    const { type, board: b } = s;
    const n = type.count;
    if (!n || !this.ink) return;
    const w = layer.weather;
    const { eye } = layer.cam;
    mul(view, s.model, this.whole);
    const [dx, dz] = [eye[0] - b.x, eye[2] - b.z];
    const look = [s.W / 2 + (dx * s.r[0] + dz * s.r[1]) / s.k, s.H - (flip ? -eye[1] : eye[1]) / s.k, (dx * s.n[0] + dz * s.n[1]) / s.k];
    if (look[2] < 0 && !b.curve) look[2] = Math.min(look[2], -1); // seen from behind they are there, too
    const sun = w.sun;
    const far = 1e4;
    const light = [s.W / 2 + (sun[0] * s.r[0] + sun[2] * s.r[1]) * far, s.H - sun[1] * far, Math.max(0.35, sun[0] * s.n[0] + sun[2] * s.n[1]) * far];
    const read = this.time > b.t0 - 0.5 && this.time < b.t1; // the air is thinner before what is being read
    s.clear = (s.clear ?? 0) + clamp((read ? 1 : 0) - (s.clear ?? 0), -0.04, 0.04);
    const haze = 1 - Math.exp(-w.haze * Math.max(0, s.far - 4 - layer.start) * (0.8 - 0.45 * s.clear));
    const { ink, ground, colors } = type.look;
    for (let k = 0; k < 5; k++) this.colors.set(colors[k] ?? ink, k * 3);
    const how = { behind: type.behind, view: this.whole, eye: look, light, time: this.time, ink, ground, colors: this.colors, rich: flip ? 0 : HEAVY[this.step], shadows: this.step < 5 && !flip, bend: s.bend, see: flip ? 0.3 : 1, // a mirror must not compete with what is read
     
      air: [...w.hazy, Math.min(0.92, haze)], lamp: [...w.lamp, b.on === 'wall' ? 0.7 : 0.5] };
    if (!flip && sun[1] > 0.2 && w.strong > 0.12 && !/wall|float|road|shadow/.test(b.on) && this.step < 5) { // what stands throws a shadow on the ground
      const [x, z] = [sun[0] / sun[1], sun[2] / sun[1]];
      const y = 0.015;
      this.matrix.set([1, 0, 0, 0, -x, 0, -z, 0, 0, 0, 1, 0, x * y, y, z * y, 1]);
      mul(view, mul(this.matrix, s.model, this.fallen), this.fallen2 ??= new Float32Array(16));
      this.ink.draw(type.pieces, n, { ...how, view: this.fallen2, lamp: [1, 1, 1, clamp(w.strong * 0.5, 0, 0.6) * (1 - haze)], thrown: true });
    }
    if (b.on === 'road') { // painted on the ground so that it stands upright for whoever comes along the way
      const [x, y, z] = b.scatter.eye;
      const h = 0.02;
      this.matrix.set([y - h, 0, 0, 0, -x, -h, -z, -1, 0, 0, y - h, 0, x * h, h * y, z * h, y]);
      mul(view, mul(this.matrix, s.model, this.fallen), this.fallen2 ??= new Float32Array(16));
      this.ink.draw(type.pieces, n, { ...how, view: this.fallen2, rich: 0, lamp: [...w.lamp, 0] });
      return;
    }
    this.ink.draw(type.pieces, n, how);
    if (s.cloud) this.ink.draw(s.cloud, n, { ...how, lamp: [...w.lamp.map((c) => c * 0.8), 0] });
  }

  /** The line that is sung at a moment, as the screen shows it: for whoever reads along or measures. */
  boxOf(s, layer, W, H) {
    const { x0, x1, y0, y1 } = s.ink;
    const m = mul(layer.view, s.model);
    const out = [Infinity, Infinity, -Infinity, -Infinity];
    for (const i of [0, 0.25, 0.5, 0.75, 1]) for (const y of [y0, y1]) {
      let [x, z] = [x0 + (x1 - x0) * i, 0];
      if (s.bend[1]) {
        const a = (x - s.bend[0]) * s.bend[1];
        [x, z] = [s.bend[0] + Math.sin(a) / s.bend[1], (Math.cos(a) - 1) / s.bend[1]];
      }
      const q = [0, 1, 3].map((r) => m[r] * x + m[4 + r] * y + m[8 + r] * z + m[12 + r]);
      const [px, py] = [((q[0] / q[2] + 1) / 2) * W, ((1 - q[1] / q[2]) / 2) * H];
      out[0] = Math.min(out[0], px); out[1] = Math.min(out[1], py); out[2] = Math.max(out[2], px); out[3] = Math.max(out[3], py);
    }
    return out;
  }
}
