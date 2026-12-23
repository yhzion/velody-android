// Wears the wardrobe: what is on her, how it comes, swings, is played with and goes, and one draw call behind her and one before her.
// Every piece is drawn once onto a sheet of the graphics card, some seconds before it is needed; from then on only numbers change.
import { before, NEAR } from './face.js';
import { artOf, COLOR, drawn, HAIR, PIECES, readLook, rgb, tailored } from './wardrobe.js';

const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const lerp = (a, b, t) => a + (b - a) * t;
const ease = (p) => p * p * (3 - 2 * p);

// ------------------------------------------------------------------ the sheet

const SHEET = 2048;
const MIPS = 3;
const MARGIN = 8; // around a piece, so that the smaller pictures of it do not touch
const FLOATS = 11; // of a corner: x y, u v, colour and opacity, depth, what it is made of, how long it is
const MOST = 2600; // corners of everything she wears

const VERT = `#version 300 es
layout(location = 0) in vec4 aP;
layout(location = 1) in vec4 aC;
layout(location = 2) in vec3 aZ;
uniform vec4 uView;
out vec2 vP, vU;
out vec4 vC;
flat out float vKind;
out float vZ, vLong;
void main() {
  vP = aP.xy;
  vU = aP.zw;
  vC = aC;
  vZ = aZ.x;
  vKind = aZ.y;
  vLong = aZ.z;
  gl_Position = vec4((aP.xy - uView.xy) / uView.zw * vec2(2, -2) + vec2(-1, 1), 0, 1);
}`;
const FRAG = `#version 300 es
precision highp float;
uniform sampler2D uSheet;
in vec2 vP, vU;
in vec4 vC;
flat in float vKind;
in float vZ, vLong;
${NEAR}
out vec4 outColor;
void main() {
  vec4 o;
  if (vKind < .5) o = texture(uSheet, vU) * vC.a;
  else { // a strand: across -1..1, along 0..1
    float u = vU.x, v = vU.y, au = abs(u), soft = fwidth(u) * 1.2;
    float body = sqrt(max(0., 1. - u * u));
    vec3 c = vC.rgb, dark = c * c * .55 + c * .12, pale = mix(c, vec3(1), .5);
    float edge = 1.;
    if (vKind < 1.5) { // hair
      float lock = .5 + .5 * sin(u * 8.5 + sin(v * 7.) * .8), fine = .5 + .5 * sin(u * 23. + v * 5.);
      c = mix(dark, c, .3 + .7 * body * mix(.72, 1., lock));
      c = mix(c, pale, smoothstep(.1, .0, abs(v - .24 - .05 * u * u - .02 * fine)) * (.35 + .4 * lock) * body);
      c = mix(c, pale, smoothstep(.07, .0, abs(v - .62 + .05 * u)) * .25 * lock * body);
    } else if (vKind < 2.5) { // a braid
      float n = v * vLong * 1.15, side = u > 0. ? .5 : 0., f = fract(n + side + au * .42);
      edge = .8 + .2 * sqrt(max(0., 1. - pow(abs(fract(n + side) * 2. - 1.), 2.)));
      c = mix(dark, c, smoothstep(0., .16, f) * smoothstep(1., .8, f) * (.55 + .45 * body));
      c = mix(c, pale, smoothstep(.2, .0, abs(f - .42)) * .4 * smoothstep(.9, .3, au));
    } else if (vKind < 3.5) { // a chain of metal links
      float n = v * vLong * .8, f = fract(n), odd = mod(floor(n), 2.);
      float ring = length(vec2(u * mix(1., 1.9, odd), (f - .5) * 1.9));
      float metal = smoothstep(.96, .86, ring) * smoothstep(.42, .52, ring);
      if (metal < .02) discard;
      c = mix(dark, c, .45 + .55 * smoothstep(.6, -.6, u + (f - .5)));
      c = mix(c, vec3(1), smoothstep(.2, .0, abs(ring - .7)) * smoothstep(.1, -.7, u + (f - .5) * 1.4) * .8);
      o = vec4(c, 1) * metal * vC.a;
    } else c = mix(dark, mix(c, pale, smoothstep(.5, .0, abs(u + .35)) * .5), .35 + .65 * body); // a cord
    if (vKind < 2.5 || vKind > 3.5) {
      float a = smoothstep(edge, edge - soft, au);
      c = mix(c, dark, smoothstep(edge - soft * 2.6, edge - soft * 1.2, au) * .75);
      o = vec4(c, 1) * a * vC.a;
    }
  }
  if (o.a < .004) discard;
  outColor = o * (1. - hidden(vP, vZ));
}`;

const pad = Object.assign(document.createElement('canvas'), { width: 16, height: 16 });
const ink = pad.getContext('2d');

/** The atelier of one graphics context: the program, the sheet and what is on it. */
export class Tailor {
  constructor(gl, parallel) {
    this.gl = gl;
    this.parallel = parallel;
    const program = (this.program = gl.createProgram());
    for (const [type, src] of [[gl.VERTEX_SHADER, VERT], [gl.FRAGMENT_SHADER, FRAG]]) {
      const s = gl.createShader(type);
      gl.shaderSource(s, src);
      gl.compileShader(s);
      gl.attachShader(program, s);
    }
    gl.linkProgram(program);
    this.sheet = gl.createTexture();
    gl.activeTexture(gl.TEXTURE2);
    gl.bindTexture(gl.TEXTURE_2D, this.sheet);
    for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
    gl.texStorage2D(gl.TEXTURE_2D, MIPS, gl.RGBA8, SHEET, SHEET);
    this.array = gl.createVertexArray();
    this.buffer = gl.createBuffer();
    this.corners = new Float32Array(MOST * FLOATS);
    gl.bindVertexArray(this.array);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
    gl.bufferData(gl.ARRAY_BUFFER, this.corners.byteLength, gl.DYNAMIC_DRAW);
    for (const [i, n, at] of [[0, 4, 0], [1, 4, 4], [2, 3, 8]]) {
      gl.enableVertexAttribArray(i);
      gl.vertexAttribPointer(i, n, gl.FLOAT, false, FLOATS * 4, at * 4);
    }
    gl.bindVertexArray(null);
    this.clear();
  }

  clear() {
    this.drawings = new Map(); // key -> { u0, v0, u1, v1, ready }
    this.waiting = [];
    this.now = 0;
  }

  ready() {
    if (this.at) return true;
    const { gl, program } = this;
    if (this.parallel && !gl.getProgramParameter(program, this.parallel.COMPLETION_STATUS_KHR)) return false;
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getAttachedShaders(program).map((s) => gl.getShaderInfoLog(s)).join('\n') + gl.getProgramInfoLog(program));
    this.at = Object.fromEntries(['uView', 'uSheet', 'uN', 'uNs', 'uFine'].map((n) => [n, gl.getUniformLocation(program, n)]));
    gl.useProgram(program);
    gl.uniform1i(this.at.uSheet, 2);
    return true;
  }

  /** The place of a drawing on the sheet; asked for the first time, it is ordered. `soon`: seconds until it is needed. */
  drawing(key, make, soon = 0) {
    let d = this.drawings.get(key);
    if (d && (d.placed || this.now < d.again)) {
      d.used = Math.max(d.used, this.now + soon);
      return d;
    }
    const { svg, box } = make();
    const half = MARGIN / 2; // of nothing on every side: the smaller pictures of it, and its edges, must not show a neighbour
    const wide = box[2] - box[0], tall = box[3] - box[1];
    const scale = Math.min(3.6, 460 / Math.max(wide, tall));
    const w = Math.ceil((wide * scale) / 4) * 4, h = Math.ceil((tall * scale) / 4) * 4;
    d = { ready: false, placed: false, x: 0, y: 0, w, h, used: this.now + soon, again: svg ? this.now + 0.5 : Infinity };
    this.drawings.delete(key);
    if (svg && this.room(d)) {
      Object.assign(d, { placed: true, u0: (d.x + half) / SHEET, v0: (d.y + half) / SHEET, u1: (d.x + half + w) / SHEET, v1: (d.y + half + h) / SHEET });
      const img = new Image(w, h);
      img.src = `data:image/svg+xml,${encodeURIComponent(svg.replace('<svg ', `<svg width="${w}" height="${h}" `))}`;
      img.decode().then(() => this.waiting.push([d, img]), () => {});
    }
    this.drawings.set(key, d);
    return d;
  }

  /** A place on the sheet: an empty one, or where only drawings lie that nobody has needed for the longest time. Those are forgotten. */
  room(d) {
    const w = d.w + MARGIN, h = d.h + MARGIN;
    const there = [...this.drawings].filter(([, o]) => o.placed);
    const xs = new Set([0, ...there.map(([, o]) => o.x + o.w + MARGIN), ...there.map(([, o]) => o.x)]);
    const ys = new Set([0, ...there.map(([, o]) => o.y + o.h + MARGIN), ...there.map(([, o]) => o.y)]);
    let best = null, least = Infinity;
    for (const y of ys) {
      if (y + h > SHEET) continue;
      for (const x of xs) {
        if (x + w > SHEET) continue;
        let last = -Infinity; // when the youngest of those that lie here was needed
        for (const [, o] of there) if (x < o.x + o.w + MARGIN && o.x < x + w && y < o.y + o.h + MARGIN && o.y < y + h && o.used > last) last = o.used;
        if (last < least) [best, least] = [[x, y], last];
      }
      if (least === -Infinity) break;
    }
    if (!best || least > this.now - 2) return false;
    [d.x, d.y] = best;
    for (const [key, o] of there) if (d.x < o.x + o.w + MARGIN && o.x < d.x + w && d.y < o.y + o.h + MARGIN && o.y < d.y + h) {
      this.drawings.delete(key);
      o.lost = true;
    }
    return true;
  }

  /** One drawing goes onto the sheet in a frame, never more. */
  sew() {
    let next = this.waiting.shift();
    while (next?.[0].lost) next = this.waiting.shift();
    if (!next) return;
    const [d, img] = next;
    const { gl } = this;
    gl.activeTexture(gl.TEXTURE2);
    gl.bindTexture(gl.TEXTURE_2D, this.sheet);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
    if (pad.width < d.w + MARGIN || pad.height < d.h + MARGIN) Object.assign(pad, { width: Math.max(pad.width, d.w + MARGIN), height: Math.max(pad.height, d.h + MARGIN) });
    for (let k = 0; k < MIPS; k++) {
      const [w, h] = [d.w >> k, d.h >> k];
      const [pw, ph] = [(d.w + MARGIN) >> k, (d.h + MARGIN) >> k]; // all of the place: another drawing may have been there
      ink.clearRect(0, 0, pw + 1, ph + 1);
      ink.drawImage(img, (MARGIN / 2) >> k, (MARGIN / 2) >> k, w, h);
      gl.texSubImage2D(gl.TEXTURE_2D, k, d.x >> k, d.y >> k, pw, ph, gl.RGBA, gl.UNSIGNED_BYTE, pad);
    }
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    d.ready = true;
  }

  send(n) {
    const { gl } = this;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, this.corners, 0, n * FLOATS);
  }

  draw(v, from, n, painter, front) {
    if (!n || !this.ready()) return;
    const { gl, at } = this;
    gl.useProgram(this.program);
    gl.activeTexture(gl.TEXTURE2);
    gl.bindTexture(gl.TEXTURE_2D, this.sheet);
    gl.uniform4f(at.uView, painter.box.x, painter.box.y, painter.box.w, painter.box.h);
    if (front) before(gl, at, v, v.at.x, v.at.y, 150 * v.headR, -1e4, painter.dpr);
    else gl.uniform1i(at.uNs, 0);
    gl.bindVertexArray(this.array);
    gl.drawArrays(gl.TRIANGLES, from, n);
    gl.bindVertexArray(null);
  }
}

// ------------------------------------------------------------------ on her

const NODES = 8;
const EXTRAS = 4; // hats, glasses, jewels, shoes and the like at a time
const leads = (w) => (w.text || w.piece.slot === 'head' ? 1 : 0);
const STEPS = 20; // pieces of a painted strand
const KINDS = { hair: 1, braid: 2, chain: 3, cord: 4 };
/** How thick a strand is along its length. */
const SHAPE = {
  hair: (v) => 0.42 + 0.62 * Math.sin(Math.min(1, v * 1.9) * Math.PI * 0.5) - 1.0 * v ** 4.5,
  braid: (v) => (v < 0.86 ? 1 - v * 0.25 : 0.62 + Math.sin(((v - 0.86) / 0.14) * Math.PI) * 0.3 - (v - 0.86) * 2.6),
  chain: () => 1,
  cord: () => 1,
};

/** A smooth line through the nodes of a strand: x (n = 0) or y (1) at the part q of its length. */
function along(p, q, n) {
  const f = q * (NODES - 1), i = Math.min(NODES - 2, Math.floor(f)), k = f - i;
  const a = p[Math.max(0, i - 1) * 2 + n], b = p[i * 2 + n], d = p[(i + 1) * 2 + n], e = p[Math.min(NODES - 1, i + 2) * 2 + n];
  return 0.5 * (2 * b + (d - a) * k + (2 * a - 5 * b + 4 * d - e) * k * k + (3 * (b - d) + e - a) * k * k * k);
}

class Strand {
  constructor(how) {
    this.how = how;
    this.p = new Float64Array(NODES * 2);
    this.o = new Float64Array(NODES * 2);
    this.fresh = true;
    // How it is combed: out of the tie in its own direction, then in an arc down her outer side. A direction for every piece, in the frame of her head.
    this.comb = new Float64Array(NODES * 2);
    const side = Math.sign(how.from[0]) || 1, [ox, oy] = how.to, from = Math.atan2(oy, ox * side), down = 1.42;
    for (let i = 1; i < NODES; i++) {
      const a = lerp(from, down, Math.min(1, (i - 1) / 3.5));
      this.comb[i * 2] = Math.cos(a) * side;
      this.comb[i * 2 + 1] = Math.sin(a);
    }
  }

  /** `at`: the screen place of its root, `m`: the matrix of her head, `r`: pixels of a unit. */
  step(dt, v, x, y, m, r, gravity) {
    const { p, o, how } = this;
    const part = (how.long * r) / (NODES - 1);
    if (this.fresh || Math.hypot(x - p[0], y - p[1]) > r * 70) {
      this.fresh = false;
      p[0] = o[0] = x;
      p[1] = o[1] = y;
      for (let a = 2; a < NODES * 2; a += 2) {
        p[a] = o[a] = p[a - 2] + ((m[0] * this.comb[a] + m[2] * this.comb[a + 1]) / r) * part;
        p[a + 1] = o[a + 1] = p[a - 1] + ((m[1] * this.comb[a] + m[3] * this.comb[a + 1]) / r) * part;
      }
    }
    const steps = Math.max(1, Math.min(4, Math.round(dt * 120)));
    const h = dt / steps;
    const g = gravity * r * h * h;
    const keep = Math.exp(-h * 3.2);
    for (let s = 1; s <= steps; s++) {
      p[0] = o[0] = lerp(p[0], x, s / steps);
      p[1] = o[1] = lerp(p[1], y, s / steps);
      for (let i = 1; i < NODES; i++) {
        const a = i * 2;
        const vx = clamp(p[a] - o[a], -part, part) * keep, vy = clamp(p[a + 1] - o[a + 1], -part, part) * keep;
        o[a] = p[a];
        o[a + 1] = p[a + 1];
        p[a] += vx;
        p[a + 1] += vy + g;
        const stiff = Math.max(0.03, 0.16 * (1 - i / 3.2)); // firm at the tie, loose at the end
        const cx = (m[0] * this.comb[a] + m[2] * this.comb[a + 1]) / r, cy = (m[1] * this.comb[a] + m[3] * this.comb[a + 1]) / r;
        p[a] += (p[a - 2] + cx * part - p[a]) * stiff;
        p[a + 1] += (p[a - 1] + cy * part - p[a + 1]) * stiff;
      }
      for (let turn = 0; turn < 4; turn++) for (let i = 1; i < NODES; i++) {
        const a = i * 2;
        if (!how.behind) { // it hangs around her, not through her, whatever shape she has just now
          const ex = p[a] - v.at.x, ey = p[a + 1] - v.at.y, det = m[0] * m[3] - m[1] * m[2] || 1;
          const ux = (m[3] * ex - m[2] * ey) / det, uy = (m[0] * ey - m[1] * ex) / det, l = Math.hypot(ux, uy) || 1, off = (60 + how.wide * 0.55) / l - 1;
          if (off > 0) {
            p[a] += (m[0] * ux + m[2] * uy) * off;
            p[a + 1] += (m[1] * ux + m[3] * uy) * off;
          }
        }
        if (i > 1) { // hair bends, it does not fold
          const bx = p[a] - p[a - 4], by = p[a + 1] - p[a - 3], b = Math.hypot(bx, by) || 1, short = part * 1.84 - b;
          if (short > 0) {
            p[a] += (bx / b) * short * 0.7;
            p[a + 1] += (by / b) * short * 0.7;
            if (i > 2) {
              p[a - 4] -= (bx / b) * short * 0.3;
              p[a - 3] -= (by / b) * short * 0.3;
            }
          }
        }
        const dx = p[a] - p[a - 2], dy = p[a + 1] - p[a - 1], l = Math.hypot(dx, dy) || 1, k = (l - part) / l;
        const own = i === 1 ? 1 : 0.55;
        p[a] -= dx * k * own;
        p[a + 1] -= dy * k * own;
        if (i > 1) {
          p[a - 2] += dx * k * (1 - own);
          p[a - 1] += dy * k * (1 - own);
        }
      }
    }
  }

  push(x, y) {
    for (let i = 2; i < NODES; i++) {
      this.o[i * 2] -= (x * i) / NODES;
      this.o[i * 2 + 1] -= (y * i) / NODES;
    }
  }
}

/** Everything one creature has on. */
export class Wardrobe {
  constructor(v) {
    this.v = v;
    this.worn = []; // pieces: { name, piece, way, colors, k, ... }
    this.own = {}; // drawn for this song
    this.count = [0, 0];
    this.lips = null;
    this.due = []; // what is to happen at a moment: { at, what: [said, hold] }
  }

  get tailor() {
    return this.v.painter.tailor;
  }

  key(w) {
    return `${w.name}:${w.way ?? ''}:${w.colors.join()}:${w.pattern}:${w.text}`;
  }

  /** The things of a look, ready to be put on: a hairdo is several pieces. */
  parts(l) {
    const hair = HAIR[l.name];
    if (!hair) {
      const piece = this.own[l.name] ?? PIECES[l.name];
      const colors = (piece.of?.[l.way] ?? piece.c).map((c, i) => l.colors[i] ?? c);
      const base = { group: l.name, name: l.name, piece, way: l.way, colors, pattern: l.pattern, text: l.text };
      return l.name === 'hoodie' ? [{ ...base, name: 'hood', piece: PIECES.hood }, base] : [base];
    }
    const { front, back, bun, tails } = hair.ways[l.way] ?? Object.values(hair.ways)[0];
    const c = l.colors[0] ?? '#4a2c23';
    const tie = l.colors[1] ?? '#ff5f8f';
    const base = { group: 'hair', pattern: '', text: '' };
    return [
      ...(back ? [{ ...base, name: back, piece: PIECES[back], colors: [c] }] : []),
      ...tails.map((how) => ({ ...base, name: 'strand', strand: new Strand(how), how, colors: [c, tie], piece: { slot: `strand${how.from}`, at: 'strand', behind: !!how.behind, z: 0.55 } })),
      { ...base, name: 'fringe', piece: PIECES.fringe, way: front, colors: [c] },
      ...(bun ? [{ ...base, name: 'bun', piece: PIECES.bun, way: bun, colors: [c, tie] }] : []),
    ];
  }

  draw(w, soon) {
    if (w.strand) {
      return w.how.tie ? this.tailor.drawing((w.id ??= `tie:${w.colors[1]}`), () => ({ svg: drawn(PIECES.scrunchie.art.scrunchie, PIECES.scrunchie.box, [w.colors[1]]), box: PIECES.scrunchie.box }), soon) : null;
    }
    return this.tailor.drawing((w.id ??= this.key(w)), () => ({ svg: drawn(artOf(w.piece, w.way), w.piece.box, w.colors, w), box: w.piece.box }), soon);
  }

  /** Has drawn what is going to be needed in so many seconds. */
  prepare(looks, soon = 0) {
    if (!this.tailor) return;
    for (const said of looks) {
      const l = typeof said === 'string' ? readLook(said, this.own) : said;
      if (l?.op === '+' || l?.op === '!') for (const w of this.parts(l)) this.draw(w, soon);
    }
  }

  /** Does what a plan says; true when it was understood. `hold`: seconds a thing for the moment stays. */
  do(said, hold = 2.5) {
    const l = typeof said === 'string' ? readLook(said, this.own) : said;
    if (!l || !this.tailor) return false;
    const group = l.name in HAIR ? 'hair' : l.name;
    const here = this.worn.filter((w) => w.group === group && w.gone == null);
    if (l.op === '-') this.away(here);
    else if (l.op === '~') for (const w of here.length ? here : this.put({ ...l, op: '!' }, hold)) w.play = 0;
    else this.put(l, l.op === '!' ? hold : null);
    return true;
  }

  put(l, hold) {
    const before = this.worn.find((w) => w.gone == null && w.group === l.name);
    if (before?.text && !l.text) l = { ...l, text: before.text, colors: l.colors.length ? l.colors : before.colors }; // the same cap, only turned
    const parts = this.parts(l);
    const slots = new Set(parts.map((w) => w.piece.slot));
    const hair = parts[0].group === 'hair';
    const same = (a, b) => a.group === b.group && !a.strand && this.key(a) === this.key(b);
    const now = this.v.time;
    for (const w of parts) {
      const old = this.worn.find((o) => o.gone == null && same(o, w));
      if (old) {
        if (old.until != null) old.until = hold == null ? null : now + hold;
        w.already = true;
      }
    }
    this.away(this.worn.filter((o) => o.gone == null && !parts.some((w) => w.already && same(o, w)) && (slots.has(o.piece.slot) || (hair && o.group === 'hair'))));
    const fresh = parts.filter((w) => !w.already);
    for (const w of fresh) Object.assign(w, { k: 0, kv: 0, born: now, gone: null, until: hold == null ? null : now + hold, play: hold == null ? null : 0, swing: 0, swingV: 0, side: this.worn.length % 2 ? -1 : 1 });
    this.worn.push(...fresh);
    this.worn.sort((a, b) => (a.piece.z ?? 1.05) - (b.piece.z ?? 1.05)); // painted from her skin outwards
    // Hair, clothes and a few things with character: with more on her nothing of it would be seen. Hats and lettering carry the idea, they go last.
    const extra = [...new Set(this.worn.filter((w) => w.gone == null && w.until == null && w.group !== 'hair' && w.piece.slot !== 'body' && w.name !== 'hood' && w.name !== 'lips').sort((a, b) => leads(a) - leads(b) || a.born - b.born).map((w) => w.group))];
    for (const group of extra.slice(0, Math.max(0, extra.length - EXTRAS))) this.away(this.worn.filter((w) => w.group === group && w.gone == null));
    if (l.name === 'lips') this.lips = rgb(fresh[0]?.colors[0] ?? l.colors[0] ?? '#e8174b');
    return fresh.length ? fresh : this.worn.filter((w) => w.group === (hair ? 'hair' : l.name) && w.gone == null);
  }

  away(list) {
    for (const w of list) {
      w.gone = this.v.time;
      w.fly = [(this.v.rand() - 0.5) * 240 + w.side * 90, -200 - this.v.rand() * 120, (this.v.rand() - 0.5) * 9];
      if (w.name === 'lips') this.lips = null;
    }
  }

  /** Has on exactly these looks, whatever it was before: the song goes on from another place. */
  become(looks) {
    this.due.length = 0;
    const names = new Set(looks.map((l) => (typeof l === 'string' ? readLook(l, this.own) : l)?.name).map((n) => (n in HAIR ? 'hair' : n)));
    this.away(this.worn.filter((w) => w.gone == null && !names.has(w.group)));
    for (const l of looks) this.do(l);
  }

  /** Everything off, softly. */
  bare() {
    this.due.length = 0;
    this.away(this.worn.filter((w) => w.gone == null));
  }

  /** The beginning of a song, with the pieces drawn for it alone. */
  begin(own = {}) {
    this.own = own;
  }

  step(t, dt, sig) {
    const { v } = this;
    if (this.tailor) this.tailor.now = t;
    for (let i = this.due.length - 1; i >= 0; i--) if (t >= this.due[i].at) this.do(...this.due.splice(i, 1)[0].what);
    const beat = v.groove > 0.05 && sig?.beat >= 0 ? Math.sin((sig.beat + sig.phase) * Math.PI) * v.groove : 0;
    const vx = v.vel.x / Math.max(1, v.pos.r);
    for (let i = this.worn.length - 1; i >= 0; i--) {
      const w = this.worn[i];
      if (w.until != null && w.gone == null && t > w.until) this.away([w]);
      if (w.gone != null && t - w.gone > 0.75) {
        this.worn.splice(i, 1);
        continue;
      }
      const to = w.gone == null ? 1 : 0;
      if (w.gone == null) {
        const drawnYet = w.strand ? true : this.draw(w).ready;
        if (drawnYet) {
          const a = 260 * (to - w.k) - 17 * w.kv; // a little over, and back
          w.kv += a * dt;
          w.k = Math.max(0, w.k + w.kv * dt);
        }
      }
      const pull = -90 * w.swing - 5 * w.swingV - vx * 1.6 - (v.headM ? v.body.at.head.a * 40 : 0) + beat * 7;
      w.swingV += pull * dt;
      w.swing = clamp(w.swing + w.swingV * dt, -0.9, 0.9);
      if (w.play != null) {
        if (w.play === 0) w.swingV += 7;
        w.play += dt;
        if (w.play > 1.3) w.play = null;
      }
    }
  }

  // ---- what the shader gets

  corner(x, y, u, w, c, a, z, kind = 0, long = 0) {
    const { corners } = this.tailor;
    const k = this.n * FLOATS;
    if (k + FLOATS > corners.length) return;
    corners[k] = x; corners[k + 1] = y; corners[k + 2] = u; corners[k + 3] = w;
    corners[k + 4] = c[0]; corners[k + 5] = c[1]; corners[k + 6] = c[2]; corners[k + 7] = a;
    corners[k + 8] = z; corners[k + 9] = kind; corners[k + 10] = long;
    this.n++;
  }

  /** A drawing: around x, y (pixels), its axes as a matrix. */
  sheet(d, box, x, y, a, b, c, e, alpha, z) {
    if (!d?.ready || alpha < 0.01) return;
    const ax = a * box[0], bx = b * box[0], cx = a * box[2], dx = b * box[2], ay = c * box[1], by = e * box[1], cy = c * box[3], dy = e * box[3];
    const px = x + ax + ay, py = y + bx + by, qx = x + cx + ay, qy = y + dx + by, rx = x + ax + cy, ry = y + bx + dy, sx = x + cx + cy, sy = y + dx + dy;
    this.reachTo(px, py); this.reachTo(qx, qy); this.reachTo(rx, ry); this.reachTo(sx, sy);
    this.corner(px, py, d.u0, d.v0, WHITE, alpha, z); this.corner(qx, qy, d.u1, d.v0, WHITE, alpha, z); this.corner(rx, ry, d.u0, d.v1, WHITE, alpha, z);
    this.corner(qx, qy, d.u1, d.v0, WHITE, alpha, z); this.corner(sx, sy, d.u1, d.v1, WHITE, alpha, z); this.corner(rx, ry, d.u0, d.v1, WHITE, alpha, z);
  }

  reachTo(x, y) {
    const { box } = this.v;
    if (x < box[0]) box[0] = x; else if (x > box[2]) box[2] = x;
    if (y < box[1]) box[1] = y; else if (y > box[3]) box[3] = y;
  }

  strand(w, m, r, z, dt) {
    const { v } = this;
    const { how, strand: s } = w;
    const [fx, fy] = how.from;
    const x = v.at.x + m[0] * fx + m[2] * fy, y = v.at.y + m[1] * fx + m[3] * fy;
    const l = Math.hypot(...how.to) || 1;
    const dir = [(m[0] * how.to[0] + m[2] * how.to[1]) / l / r, (m[1] * how.to[0] + m[3] * how.to[1]) / l / r];
    if (w.play === 0 || (w.play != null && w.play - dt <= 0)) s.push(r * 2.4 * Math.sign(fx || 1), -r * 1.6);
    s.step(dt, v, x, y, m, r, 520);
    const c = (w.rgb ??= rgb(w.colors[0]));
    const alpha = w.gone == null ? Math.min(1, w.k * 1.4) : clamp(1 - (v.time - w.gone) / 0.4, 0, 1);
    const kind = KINDS[how.kind], wide = how.wide * r * Math.min(1, w.k), shape = SHAPE[how.kind];
    const p = s.p;
    const long = how.long / how.wide;
    let [lx, ly, mx, my, lq] = [0, 0, 0, 0, 0]; // the last pair of points
    for (let i = 0; i <= STEPS; i++) {
      const q = i / STEPS, to = Math.min(1, q + 0.02), fro = Math.max(0, q - 0.02);
      const px = along(p, q, 0), py = along(p, q, 1), dx = along(p, to, 0) - along(p, fro, 0), dy = along(p, to, 1) - along(p, fro, 1);
      const k = (Math.max(0.04, shape(q)) * wide) / (Math.hypot(dx, dy) || 1);
      const ax = px - dy * k, ay = py + dx * k, bx = px + dy * k, by = py - dx * k;
      if (i) {
        this.corner(lx, ly, -1, lq, c, alpha, z, kind, long); this.corner(mx, my, 1, lq, c, alpha, z, kind, long); this.corner(ax, ay, -1, q, c, alpha, z, kind, long);
        this.corner(mx, my, 1, lq, c, alpha, z, kind, long); this.corner(bx, by, 1, q, c, alpha, z, kind, long); this.corner(ax, ay, -1, q, c, alpha, z, kind, long);
      }
      this.reachTo(ax, ay);
      this.reachTo(bx, by);
      lx = ax; ly = ay; mx = bx; my = by; lq = q;
    }
    if (how.tie) {
      const k = r * 1.05 * w.k, a = Math.atan2(dir[1], dir[0]);
      this.sheet(this.draw(w), PIECES.scrunchie.box, x + dir[0] * 4 * r, y + dir[1] * 4 * r, Math.cos(a) * k, Math.sin(a) * k, -Math.sin(a) * k, Math.cos(a) * k, alpha, z + r);
    }
  }

  /** Where a piece is this moment: [x, y in her units, turn, size x, size y]. */
  place(w, t, out) {
    const { v } = this;
    const f = v.face;
    const { at } = w.piece;
    const q = w.play == null ? 0 : Math.sin(Math.min(1, w.play / 1.1) * Math.PI);
    const float = Math.sin(t * 1.9 + w.born * 3) * 2.2;
    let [x, y, a, sx, sy] = [0, 0, 0, 1, 1];
    const side = w.side;
    const eyes = Math.hypot(f[4] - f[0], f[5] - f[1]) / 35;
    if (at === 'eyes') {
      x = (f[0] + f[4]) / 2;
      y = (f[1] + f[5]) / 2;
      a = Math.atan2(f[5] - f[1], f[4] - f[0]);
      y -= 1.5;
      sx = eyes * 0.92;
      sy = v.how.k * 0.9;
    } else if (at === 'cheeks') [x, y, sx, sy] = [f[52], f[53] + 1, v.how.k, v.how.k];
    else if (at === 'mouth') [x, y, a, sx, sy] = [f[24] + side * 35, f[25] + 31 + float * 0.4, side * 0.2, 0.98, 0.98];
    else if (at === 'front') [x, y, a, sx, sy] = [side * 56, 42 + float, side * 0.1, 1.1, 1.1];
    else if (at === 'side') [x, y, sx, sy] = [side * 88, 34 + float, 1.1, 1.1];
    else if (at === 'belly') [x, y, a] = [4, 44, -0.05];
    else if (at === 'over') [x, y, a, sx, sy] = [side * 42, -74 + float * 0.5, side * -0.2, 1.45, 1.45];
    else if (at === 'balloon') [x, y, a, sx, sy] = [side * 84, -58 + float * 1.6, side * 0.06, 1.25, 1.25];
    if (at === 'balloon' || at === 'ears' || w.piece.slot === 'neck') a += w.swing * 0.35;
    if (at === 'drop') x += Math.sin(v.facing.yaw + v.head.yaw.x) * (w.piece.behind ? -4 : 5);
    switch (q ? w.piece.play : '') {
      case 'peek': y += q * 14; a += q * 0.05; break;
      case 'tip': y -= q * 9; a += q * 0.24; break;
      case 'bounce': y -= Math.abs(Math.sin(w.play * 9)) * 12 * q; break;
      case 'shake': a += Math.sin(w.play * 38) * 0.16 * q; break;
      case 'swing': a += Math.sin(w.play * 7) * 0.4 * q; break;
      case 'spin': a += (1 - Math.cos(Math.min(1, w.play / 0.9) * Math.PI)) * Math.PI; break;
      case 'beat': sx *= 1 + 0.24 * q * Math.abs(Math.sin(w.play * 9)); sy = sx; break;
      case 'flap': sx *= 1 - 0.45 * Math.abs(Math.sin(w.play * 11)) * q; break;
      case 'draw': x = f[24] + Math.sin(w.play * 9) * 10; y = f[25] + 26; a = 0; break;
      case 'stomp': y -= Math.abs(Math.sin(w.play * 10)) * 5 * q; break;
      case 'flash': case 'pop': sx *= 1 + 0.2 * q; sy *= 1 + 0.2 * q; break;
      case 'strum': a += Math.sin(w.play * 24) * 0.03 * q; break;
    }
    out[0] = x; out[1] = y; out[2] = a; out[3] = sx; out[4] = sy;
  }

  /** Corners for all of it, first what is behind her. */
  build(t, dt) {
    const { v } = this;
    this.n = 0;
    this.count[0] = this.count[1] = 0;
    if (!this.worn.length || !v.headR) return;
    const { headM: m, headR: r } = v;
    const near = v.body.at.head.z * v.data[40];
    for (const behind of [true, false]) {
      const from = this.n;
      for (const w of this.worn) {
        if (!!w.piece.behind !== behind || w.k < 0.02) continue;
        const z = near + (w.piece.z ?? 1.05) * 60 * r;
        if (w.strand) {
          this.strand(w, m, r, z, dt);
          continue;
        }
        const age = w.gone == null ? 0 : t - w.gone;
        const alpha = clamp(w.k * 1.6, 0, 1) * (1 - ease(clamp(age / 0.6, 0, 1))) * v.how.out;
        const o = PLACE;
        this.place(w, t, o);
        if (w.gone != null) { // off it goes
          o[0] += w.fly[0] * age;
          o[1] += w.fly[1] * age + 420 * age * age;
          o[2] += w.fly[2] * age;
        }
        const grow = w.gone == null ? w.k : 1;
        const cos = Math.cos(o[2]) * grow, sin = Math.sin(o[2]) * grow;
        const twice = w.piece.at === 'cheeks' || w.piece.at === 'ears';
        for (let s = twice ? -1 : 1; s <= 1; s += 2) {
          let [x, y] = o;
          if (w.piece.at === 'ears') [x, y] = [s * 58, 10];
          else if (twice && s > 0) [x, y] = [v.face[54], v.face[55] + 1];
          this.sheet(this.draw(w), w.piece.box, v.at.x + m[0] * x + m[2] * y, v.at.y + m[1] * x + m[3] * y,
            (m[0] * cos + m[2] * sin) * o[3], (m[1] * cos + m[3] * sin) * o[3], (m[2] * cos - m[0] * sin) * o[4], (m[3] * cos - m[1] * sin) * o[4], alpha, z);
        }
      }
      this.count[behind ? 0 : 1] = this.n - from;
    }
    if (this.n) this.tailor.send(this.n);
  }

  behind(gl, painter) {
    if (this.count[0]) this.tailor.draw(this.v, 0, this.count[0], painter, false);
  }

  front(gl, painter) {
    if (this.count[1]) this.tailor.draw(this.v, this.count[0], this.count[1], painter, true);
  }
}
const WHITE = [1, 1, 1];
const PLACE = new Float64Array(5);
export { COLOR, readLook, tailored };
