// Wears the wardrobe: what is on her, how it comes, swings, is played with and goes, and one draw call behind her and one before her.
// Every piece is drawn once onto a sheet of the graphics card, some seconds before it is needed; from then on only numbers change.
import { before, NEAR } from './face.js';
import { artOf, COLOR, drawn, PIECES, readLook, rgb, tailored } from './wardrobe.js';

const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const ease = (p) => p * p * (3 - 2 * p);

// ------------------------------------------------------------------ the sheet

const SHEET = 2048;
const MIPS = 3;
const MARGIN = 8; // around a piece, so that the smaller pictures of it do not touch
const FLOATS = 6; // of a corner: x y, u v, opacity, depth
const MOST = 600; // corners of everything she wears

const VERT = `#version 300 es
layout(location = 0) in vec4 aP;
layout(location = 1) in vec2 aZ;
uniform vec4 uView;
out vec2 vP, vU;
out float vA, vZ;
void main() {
  vP = aP.xy;
  vU = aP.zw;
  vA = aZ.x;
  vZ = aZ.y;
  gl_Position = vec4((aP.xy - uView.xy) / uView.zw * vec2(2, -2) + vec2(-1, 1), 0, 1);
}`;
const FRAG = `#version 300 es
precision highp float;
uniform sampler2D uSheet;
in vec2 vP, vU;
in float vA, vZ;
${NEAR}
out vec4 outColor;
void main() {
  vec4 o = texture(uSheet, vU) * vA;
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
    for (const [i, n, at] of [[0, 4, 0], [1, 2, 4]]) {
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

const EXTRAS = 4; // hats, jewels, shoes and the like at a time
const leads = (w) => (w.text || w.piece.slot === 'head' ? 1 : 0);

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

  /** The thing of a look, ready to be put on. */
  thing(l) {
    const piece = this.own[l.name] ?? PIECES[l.name];
    const colors = (piece.of?.[l.way] ?? piece.c).map((c, i) => l.colors[i] ?? c);
    const tint = piece.slot === 'hands' || piece.slot === 'feet' ? rgb(colors[0]) : null;
    return { name: l.name, piece, way: l.way, colors, tint, pattern: l.pattern, text: l.text };
  }

  draw(w, soon) {
    return this.tailor.drawing((w.id ??= this.key(w)), () => ({ svg: drawn(artOf(w.piece, w.way), w.piece.box, w.colors, w), box: w.piece.box }), soon);
  }

  /** Has drawn what is going to be needed in so many seconds. */
  prepare(looks, soon = 0) {
    if (!this.tailor) return;
    for (const said of looks) {
      const l = typeof said === 'string' ? readLook(said, this.own) : said;
      if (l?.op === '+' || l?.op === '!') this.draw(this.thing(l), soon);
    }
  }

  /** Does what a plan says; true when it was understood. `hold`: seconds a thing for the moment stays. */
  do(said, hold = 2.5) {
    const l = typeof said === 'string' ? readLook(said, this.own) : said;
    if (!l || !this.tailor) return false;
    const here = this.worn.find((w) => w.name === l.name && w.gone == null);
    if (l.op === '-') this.away(here ? [here] : []);
    else if (l.op === '~') (here ?? this.put({ ...l, op: '!' }, hold)).play = 0;
    else this.put(l, l.op === '!' ? hold : null);
    return true;
  }

  put(l, hold) {
    const before = this.worn.find((w) => w.gone == null && w.name === l.name);
    if (before?.text && !l.text) l = { ...l, text: before.text, colors: l.colors.length ? l.colors : before.colors }; // the same cap, only turned
    const w = this.thing(l);
    const now = this.v.time;
    const until = hold == null ? null : now + hold;
    if (before && this.key(before) === this.key(w)) {
      if (before.until != null) before.until = until;
      return before;
    }
    this.away(this.worn.filter((o) => o.gone == null && o.piece.slot === w.piece.slot));
    Object.assign(w, { k: 0, kv: 0, born: now, gone: null, until, play: hold == null ? null : 0, swing: 0, swingV: 0, side: this.worn.length % 2 ? -1 : 1 });
    this.worn.push(w);
    this.worn.sort((a, b) => (a.piece.z ?? 1.05) - (b.piece.z ?? 1.05)); // painted from her skin outwards
    // A few things with character: with more on her nothing of it would be seen. Hats and lettering carry the idea, they go last.
    const extra = this.worn.filter((o) => o.gone == null && o.until == null && o.name !== 'lips').sort((a, b) => leads(a) - leads(b) || a.born - b.born);
    this.away(extra.slice(0, Math.max(0, extra.length - EXTRAS)));
    if (l.name === 'lips') this.lips = rgb(w.colors[0]);
    return w;
  }

  away(list) {
    for (const w of list) {
      w.gone = this.v.time;
      w.yaw = this.v.facing.yaw;
      w.front = this.v.body.front;
      w.profile = this.v.body.side;
      w.fly = [(this.v.rand() - 0.5) * 240 + w.side * 90, -200 - this.v.rand() * 120, (this.v.rand() - 0.5) * 9];
      if (w.name === 'lips') this.lips = null;
    }
  }

  /** Has on exactly these looks, whatever it was before: the song goes on from another place. */
  become(looks) {
    this.due.length = 0;
    const names = new Set(looks.map((l) => (typeof l === 'string' ? readLook(l, this.own) : l)?.name));
    this.away(this.worn.filter((w) => w.gone == null && !names.has(w.name)));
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
    v.body.dress.hand = v.body.dress.foot = null;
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
      if (w.tint && w.gone == null) v.body.dress[w.piece.slot === 'hands' ? 'hand' : 'foot'] = w.tint;
      if (w.gone == null) {
        if (this.draw(w).ready) {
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

  corner(x, y, u, w, a, z) {
    const { corners } = this.tailor;
    const k = this.n * FLOATS;
    if (k + FLOATS > corners.length) return;
    corners[k] = x; corners[k + 1] = y; corners[k + 2] = u; corners[k + 3] = w;
    corners[k + 4] = a; corners[k + 5] = z;
    this.n++;
  }

  /** A drawing: around x, y (pixels), its axes as a matrix. */
  sheet(d, box, x, y, a, b, c, e, alpha, z) {
    if (!d?.ready || alpha < 0.01) return;
    const ax = a * box[0], bx = b * box[0], cx = a * box[2], dx = b * box[2], ay = c * box[1], by = e * box[1], cy = c * box[3], dy = e * box[3];
    const px = x + ax + ay, py = y + bx + by, qx = x + cx + ay, qy = y + dx + by, rx = x + ax + cy, ry = y + bx + dy, sx = x + cx + cy, sy = y + dx + dy;
    this.reachTo(px, py); this.reachTo(qx, qy); this.reachTo(rx, ry); this.reachTo(sx, sy);
    this.corner(px, py, d.u0, d.v0, alpha, z); this.corner(qx, qy, d.u1, d.v0, alpha, z); this.corner(rx, ry, d.u0, d.v1, alpha, z);
    this.corner(qx, qy, d.u1, d.v0, alpha, z); this.corner(sx, sy, d.u1, d.v1, alpha, z); this.corner(rx, ry, d.u0, d.v1, alpha, z);
  }

  reachTo(x, y) {
    const { box } = this.v;
    if (x < box[0]) box[0] = x; else if (x > box[2]) box[2] = x;
    if (y < box[1]) box[1] = y; else if (y > box[3]) box[3] = y;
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
    if (at === 'cheeks') [x, y, sx, sy] = [f[52], f[53] + 1, v.how.k, v.how.k];
    else if (at === 'mouth') [x, y, a, sx, sy] = [f[24] + side * 35, f[25] + 31 + float * 0.4, side * 0.2, 0.98, 0.98];
    else if (at === 'front') [x, y, a, sx, sy] = [side * 56, 42 + float, side * 0.1, 1.1, 1.1];
    else if (at === 'side') [x, y, sx, sy] = [side * 88, 34 + float, 1.1, 1.1];
    else if (at === 'belly') [x, y, a] = [4, 44, -0.05];
    else if (at === 'over') [x, y, a, sx, sy] = [side * 42, -74 + float * 0.5, side * -0.2, 1.45, 1.45];
    else if (at === 'balloon') [x, y, a, sx, sy] = [side * 84, -58 + float * 1.6, side * 0.06, 1.25, 1.25];
    if (at === 'balloon' || at === 'ears' || w.piece.slot === 'neck') a += w.swing * 0.35;
    if (w.piece.slot === 'head' && !v.painter.canvas) y -= 13; // in the space of a song she is small, and her eyes must be seen
    if (at === 'drop') x += Math.sin(v.facing.yaw + v.head.yaw.x) * (w.piece.behind ? -4 : 5);
    switch (q ? w.piece.play : '') {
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
  build(t) {
    const { v } = this;
    this.n = 0;
    this.sole = 0;
    this.count[0] = this.count[1] = 0;
    if ((!this.worn.length && !v.held) || !v.headR) return;
    const { headM: m, headR: r } = v;
    const near = v.body.at.head.z * v.data[40];
    for (const behind of [true, false]) {
      const from = this.n;
      for (const w of this.worn) {
        if (!!w.piece.behind !== behind || w.k < 0.02) continue;
        // The paired sprites fit only the round drop. On a dancer their colour follows the moving hands or feet.
        if (w.tint && (w.piece.slot === 'hands' ? v.body.grown[0] || v.body.grown[1] : v.body.grown[2])) continue;
        const z = near + (w.piece.z ?? 1.05) * 60 * r;
        const age = w.gone == null ? 0 : t - w.gone;
        const alpha = clamp(w.k * 1.6, 0, 1) * (1 - ease(clamp(age / 0.6, 0, 1))) * v.how.out;
        const face = /^(cheeks|mouth|front|belly)$/.test(w.piece.at);
        const visible = face ? ease(clamp(Math.cos(w.yaw ?? v.facing.yaw) * 3, 0, 1)) : 1;
        if (!visible) continue;
        const o = PLACE;
        this.place(w, t, o);
        if (w.gone != null) o[2] += w.fly[2] * age;
        const grow = w.gone == null ? w.k : 1;
        const cos = Math.cos(o[2]) * grow, sin = Math.sin(o[2]) * grow;
        const twice = w.piece.at === 'cheeks' || w.piece.at === 'ears';
        const front = w.front ?? v.body.front, profile = w.profile ?? v.body.side;
        for (let s = twice ? -1 : 1; s <= 1; s += 2) {
          let [x, y] = o;
          if (w.piece.at === 'ears') [x, y] = [s * 58 * front, 10];
          else if (twice && s > 0) [x, y] = [v.face[54], v.face[55] + 1];
          if (w.piece.at === 'front' || w.piece.at === 'belly') x = x * front + 40 * profile;
          const opacity = w.piece.at === 'ears' ? ease(clamp(1 - s * profile * 1.6, 0, 1)) : visible;
          if (w.gone != null) {
            x += w.fly[0] * age;
            y += w.fly[1] * age + 420 * age * age;
          }
          if (w.piece.at === 'feet' && w.gone == null) {
            const [left, , right, bottom] = w.piece.box;
            this.sole = v.at.y + m[1] * x + m[3] * y + grow * (Math.max(left * m[1], right * m[1]) + (bottom - 3) * m[3]);
          }
          this.sheet(this.draw(w), w.piece.box, v.at.x + m[0] * x + m[2] * y, v.at.y + m[1] * x + m[3] * y,
            (m[0] * cos + m[2] * sin) * o[3], (m[1] * cos + m[3] * sin) * o[3], (m[2] * cos - m[0] * sin) * o[4], (m[3] * cos - m[1] * sin) * o[4], alpha * opacity, z);
        }
      }
      if (!behind) v.held?.draw(this);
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
const PLACE = new Float64Array(5);
export { COLOR, readLook, tailored };
