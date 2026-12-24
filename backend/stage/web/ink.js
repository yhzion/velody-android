// Draws letters as matter: cut paper, ink, neon, clay, metal, water, chalk, glass or print, out of the numbers that type.js writes and
// the distance fields of field.js. It owns no canvas and no camera: whoever has a WebGL2 context hands them in, so that letters
// can stand in one space with everything else. World units are CSS pixels, y down, z towards the viewer; colours are premultiplied.
import { N } from './field.js';

export const MATTERS = ['paper', 'ink', 'neon', 'clay', 'metal', 'water', 'chalk', 'glass', 'print'];
const GRID = 8; // squares on a side of a piece, so that it can bend
const SIZE = 48; // numbers for one piece, as in type.js
const [FLAT, CLEAR, PLAIN] = [[0, 0], [0, 0, 0, 0], [1, 1, 1, 1]];

// a0 x y z angle | a1 width height lean slot | a2 a3 corners in the field | a4 colour, how much of it is there | a5 bend twist melt puff
// b0 b1 the letters on either side: slot and how much they flow together, where, how large
// a6 weight line wipe heat | a7 second slot, mix, seed, channel | a8 yaw pitch wave glow | a9 em of the field, dim, depth, em in px
const VERTEX = `#version 300 es
precision highp float;
layout(location=0) in vec2 g;
layout(location=1) in vec4 a0; layout(location=2) in vec4 a1; layout(location=3) in vec4 a2; layout(location=4) in vec4 a3; layout(location=5) in vec4 a4;
layout(location=6) in vec4 a5; layout(location=7) in vec4 a6; layout(location=8) in vec4 a7; layout(location=9) in vec4 a8; layout(location=10) in vec4 a9; layout(location=11) in vec4 b0; layout(location=12) in vec4 b1;
uniform mat4 uView; uniform vec3 uEye; uniform float uTime; uniform vec2 uShift, uBend; // around a pillar: its middle, one through its radius
out vec2 vUv, vG, vWorld;
flat out vec4 fColor, fShape, fInk, fMore, fCell; flat out vec3 fSide; flat out vec4 fTurn, fLeft, fRight;
void main() {
  vec2 middle = (a2.xy + a2.zw + a3.xy + a3.zw) * .25;
  vec2 uv = mix(mix(a2.xy, a2.zw, g.x), mix(a3.zw, a3.xy, g.x), g.y);
  if (a7.w < 3.5) uv.y += a5.z * .55 * g.y; // room for what runs down
  fLeft = b0; fRight = b1;
  vec2 l = (uv - middle) * a1.xy, hs = a1.xy * .5;
  float tw = a5.y * l.y / hs.y;
  vec3 p = vec3(l.x * cos(tw), l.y, l.x * sin(tw));
  p.x -= a1.z * l.y;
  if (abs(a5.x) > .002) { float R = hs.x / a5.x, th = p.x / R, r = R - p.y; p.xy = vec2(sin(th) * r, R - cos(th) * r); }
  if (a8.z > 0.) { float w = (a0.x + l.x) * .011 - uTime * 3.1; p.y += sin(w) * a8.z * a9.w * .12; p.z += cos(w) * a8.z * a9.w * .3; }
  vec2 y = vec2(cos(a8.x), sin(a8.x)), x = vec2(cos(a8.y), sin(a8.y)), r = vec2(cos(a0.w), sin(a0.w));
  p = vec3(p.x * y.x + p.z * y.y, p.y, p.z * y.x - p.x * y.y);
  p = vec3(p.x, p.y * x.x - p.z * x.y, p.z * x.x + p.y * x.y);
  p = vec3(p.x * r.x - p.y * r.y, p.x * r.y + p.y * r.x, p.z);
  vec3 at = a0.xyz + p;
  at.xy += uShift * a9.w;
  // Where the sides of a thick letter show: the way of a look through its face, in its own directions.
  vec3 v = normalize(uEye - a0.xyz);
  v.xy = vec2(v.x * r.x + v.y * r.y, v.y * r.x - v.x * r.y);
  v = vec3(v.x, v.y * x.x + v.z * x.y, v.z * x.x - v.y * x.y);
  v = vec3(v.x * y.x - v.z * y.y, v.y, v.z * y.x + v.x * y.y);
  vec2 s = -v.xy / (abs(v.z) < .25 ? .25 : abs(v.z));
  fSide = vec3(s * a9.w / a1.xy, v.z);
  vUv = uv; vG = g; vWorld = at.xy;
  fColor = a4; fShape = vec4(a5.z, a5.w, a6.x, a6.y); fInk = vec4(a6.z, a6.w, a8.w, a9.y); fMore = a7; fCell = vec4(a1.w, a9.x, a9.z, a9.w);
  fTurn = vec4(r, y.y, x.y);
  if (uBend.y != 0.) { float t = (at.x - uBend.x) * uBend.y, r = 1. / uBend.y + at.z; at.x = uBend.x + sin(t) * r; at.z = cos(t) * r - 1. / uBend.y; }
  gl_Position = uView * vec4(at, 1.);
}`;

const FRAGMENT = `#version 300 es
precision highp float; precision highp sampler2DArray;
uniform sampler2DArray uField; uniform sampler2D uNoise;
uniform vec3 uInk, uGround, uC[5], uLight; uniform float uTime, uRich, uBright, uSee; uniform int uPass; uniform vec2 uShade; uniform vec4 uAir, uLamp; // the haze before it, the light of its place and how dark its shadow is
in vec2 vUv, vG, vWorld;
flat in vec4 fColor, fShape, fInk, fMore, fCell; flat in vec3 fSide; flat in vec4 fTurn, fLeft, fRight;
out vec4 o;
int ch; float cell;
float raw(vec2 uv) {
  float d = texture(uField, vec3(uv, fCell.x))[ch];
  if (fMore.y > .001) d = mix(d, texture(uField, vec3(uv, fMore.x)).a, fMore.y);
  return d;
}
float join(float d, vec4 o, vec2 uv) { // the smooth union of two shapes
  float k = fract(o.x) * .22 + .0001;
  float e = texture(uField, vec3((uv - .5) * o.w + .5 + o.yz, floor(o.x))).a;
  float h = clamp(.5 + .5 * (d - e) / k, 0., 1.);
  return mix(e, d, h) + k * h * (1. - h);
}
float field(vec2 uv) {
  if (fShape.x > .001) { // it runs down
    float n = textureLod(uNoise, vec2(uv.x * .8 + fMore.z, .37), 2.5).r;
    float run = fShape.x * (.12 + 1.5 * smoothstep(.36, .62, n)) * max(0., uv.y - .3);
    uv.y -= run; uv.x += (texture(uNoise, uv * .5 + uTime * .02).r - .5) * fShape.x * .05;
  }
  float d = raw(uv);
  if (fLeft.x > -.5) d = join(d, fLeft, uv);
  if (fRight.x > -.5) d = join(d, fRight, uv);
  d += fShape.z * .055 + fShape.y * .014 + fShape.x * .012;
  return fShape.w > .001 ? mix(d, .011 - abs(d - .013), fShape.w) : d;
}
vec2 slope(vec2 uv) {
  vec2 e = vec2(1.4 / ${N}., 0.);
  vec2 g = vec2(field(uv + e.xy) - field(uv - e.xy), field(uv + e.yx) - field(uv - e.yx)) / (2.8 / ${N}. * cell);
  return vec2(g.x * fTurn.x - g.y * fTurn.y, g.x * fTurn.y + g.y * fTurn.x); // as it lies in the world
}
float lum(vec3 c) { return dot(c, vec3(.3, .59, .11)); }
/** What must be read never sinks into the dark, or into the light where the ink is dark. */
vec3 clear(vec3 c, vec3 base) {
  float l = lum(c), b = lum(base);
  return uBright > .5 ? mix(c, base, smoothstep(b * .7, b * .3, l) * .75) : mix(c, base, smoothstep(b + .12, b + .45, l) * .7);
}
void main() {
  ch = int(fMore.w + .5); bool cut = ch >= 4; if (cut) ch -= 4;
  cell = fCell.y;
  vec3 base = fColor.rgb;
  if (fCell.x < -.5) { // a thread
    if (uPass == 0) discard;
    float a = fColor.a * smoothstep(0., .25, vG.x) * smoothstep(1., .75, vG.x);
    o = vec4(base * a, a); return;
  }
  vec2 e = vUv * cell;
  float px = max(1e-5, (length(dFdx(e)) + length(dFdy(e))) * .5);
  float see = fColor.a;
  if (cut) { vec2 w = fwidth(vG); vec2 q = min(vG, 1. - vG) / max(w, 1e-4); see *= clamp(min(q.x, q.y) + .3, 0., 1.); }
  float d = field(vUv);
  vec4 grain = texture(uNoise, vWorld / 420. + fMore.z);
  if (fInk.x < .999) { // written from the left, with a dry edge
    float s = vUv.x * .74 + vUv.y * .2 + (texture(uNoise, vUv * vec2(.35, 2.4) + fMore.z).r - .5) * .22;
    see *= smoothstep(0., .035, fInk.x * 1.16 - .04 - s);
  }
  if (uPass == 2) { o = vec4(0., 0., 0., smoothstep(-px, px, d) * see * uLamp.a); return; } // thrown on the ground
  if (uPass == 0) { // what lies under a letter: its shadow, and a breath of the ground that keeps the world off
#if defined(PAPER) || defined(CLAY) || defined(METAL) || defined(PRINT)
    float s = smoothstep(-.09, .05, raw(vUv - uShade / cell) + fShape.z * .055) * .42;
#else
    float s = 0.;
#endif
    float h = smoothstep(-.17, .0, d); h = (h * h * .3 + smoothstep(-.075, .0, d) * .45) * (1. - .75 * fInk.w); // close to the edge the ground is itself, whatever the world does
#ifdef NEON
    if (uBright < .5) { o = vec4(uGround * h * .7, h * .7) * see * uLamp.a; return; }
    float glow = exp(min(0., d) * 17.) * (1. - smoothstep(-.12, -.17, d)); // light needs dark around it
    vec3 c = base * glow * .5;
    o = vec4(uGround * h * .35 + c * (.6 + fInk.y * .6), min(1., h * .7 + glow * .16)) * see; return;
#endif
    float a = h + s - h * s;
    o = vec4(uGround * h * (1. - s), a) * see * uLamp.a; return;
  }
  float heat = fInk.y, a = smoothstep(-px * .75, px * .75, d);
  vec3 c = base;
  vec3 L = normalize(vec3(uLight.xy - vWorld, uLight.z));
  float thick = 0.; vec3 sideC = base * .55;
#if defined(CLAY)
  thick = .085;
#elif defined(METAL)
  thick = .1; sideC = mix(base * .3, uC[1] * .4, .4);
#elif defined(PAPER)
  thick = .028; sideC = base * .74;
#elif defined(GLASS)
  thick = .09; sideC = mix(base, uC[1], .5) * .75;
#elif defined(PRINT)
  thick = .0;
#endif
  thick *= fCell.z * uRich;
  float sa = 0.;
  if (thick > .004 && a < .99) { // its sides, looked for along the way of the eye
    vec2 way = fSide.xy * thick; float best = -1., t = 1.;
    for (int i = 1; i <= 6; i++) { float q = float(i) / 6.; float f = field(vUv - way * q); if (f > best) { best = f; t = q; } }
    sa = smoothstep(-px, px, best);
    if (sa > 0.) {
      vec2 g = slope(vUv - way * t);
      float lit = .55 + .55 * dot(-normalize(g + 1e-4), L.xy);
      sideC *= (.55 + .75 * lit) * (1.12 - .42 * t);
    }
  }
#if defined(PAPER)
  float fibre = texture(uNoise, vWorld / 190. + fMore.z).b;
  c = base * (.94 + .1 * grain.r + .07 * (fibre - .5));
  vec2 g = slope(vUv);
  float rim = smoothstep(.016, .002, d);
  c *= 1. + rim * .22 * dot(-g, L.xy);
  c += (grain.g - .5) * .035;
  c *= .97 + .06 * smoothstep(-.3, .6, dot(vec2(fTurn.y, fTurn.x), L.xy));
#elif defined(INK)
  float rough = texture(uNoise, vUv * 1.3 + fMore.z).r - .5;
  d += rough * .02 + (grain.g - .5) * .006; a = smoothstep(-px, px + .006, d);
  float pool = smoothstep(.045, .0, d);
  float wash = texture(uNoise, vUv * .6 + fMore.z * 3.).r;
  a *= .8 + .2 * smoothstep(.25, .6, wash + pool * .5);
  c = mix(base, uBright > .5 ? base * 1.15 : base * .55, pool * .6);
  c = mix(c, uC[2], smoothstep(.55, .85, wash) * .22);
  float bleed = exp(min(d, 0.) * 34.) * smoothstep(.35, .75, texture(uNoise, vUv * 2.3 + fMore.z).r) * .24;
  a = max(a, bleed);
#elif defined(NEON)
  float w = .0135 + .004 * heat;
  float tube = abs(d - .02);
  float buzz = .93 + .07 * sin(uTime * 61. + fMore.z * 40.) * step(.93, texture(uNoise, vec2(uTime * .11, fMore.z)).r);
  float core = smoothstep(w + px, w * .35, tube), glow = exp(-tube * 34.), wide = exp(min(0., d) * 13.) * step(-.165, d);
  float body = smoothstep(-px, px, d);
  c = (base * glow * (1.05 + heat) + mix(vec3(1.), base, .16) * core + base * wide * .16) * buzz;
  float little = 1. - smoothstep(40., 120., fCell.w); // small letters shine as a whole
  a = max(max(core, glow * .8), body * mix(.5, .95, little));
  c += mix(base, vec3(1.), .5 * little) * body * mix(.3, .85, little);
  see *= mix(1., .35, fInk.w);
  if (uBright < .5) { c = mix(base, vec3(1.), .12 * core); a = body; } // before a bright place a tube is dark glass: light would not be seen there
#elif defined(CLAY)
  float w = .06 + .03 * fShape.y, k = clamp(d / w, 0., 1.), h = sqrt(1. - (1. - k) * (1. - k));
  vec2 g = slope(vUv);
  vec2 bump = (vec2(texture(uNoise, vWorld / 150. + fMore.z).r, texture(uNoise, vWorld / 150. + fMore.z + .31).r) - .5) * .5;
  vec3 n = normalize(vec3(-g * (1. - k) / max(h, .22) + bump, 1.05));
  float lit = max(0., dot(n, L)), wrap = .5 + .5 * dot(n, L);
  c = base * (.42 + .72 * wrap) + mix(uC[3], vec3(1.), .5) * pow(max(0., dot(n, normalize(L + vec3(0., 0., 1.)))), 26.) * .28;
  c *= .82 + .18 * smoothstep(0., .4, k);
  c += base * lit * .1;
#elif defined(METAL)
  float w = .042, k = clamp(d / w, 0., 1.);
  vec2 g = slope(vUv);
  vec3 n = normalize(vec3(-g * (1. - smoothstep(.0, 1., k)) * 1.5, 1.));
  n.xy += vec2(fTurn.z, -fTurn.w) * .8 + (vUv - .5) * vec2(.35, .7) + (texture(uNoise, vWorld / 900.).r - .5) * .35; // no metal is quite flat
  vec3 r = reflect(vec3(0., 0., -1.), normalize(n));
  float y = r.y + .08 * sin(r.x * 5. + vWorld.x * .004 + uTime * .5);
  vec3 sky = mix(vec3(1.), base, .35), dark = mix(base * .56, uC[1], .15);
  c = mix(sky, base * .84, smoothstep(-.75, -.1, y));
  c = mix(c, dark, smoothstep(-.06, .015, y) * smoothstep(.32, .05, y));
  c = mix(c, mix(base, uC[1], .22) * .97, smoothstep(.08, .55, y));
  c += pow(max(0., dot(normalize(n), normalize(L + vec3(0., 0., 1.)))), 60.) * .9;
#elif defined(WATER) || defined(GLASS)
  float w = .075, k = clamp(d / w, 0., 1.);
#ifdef WATER
  vec2 q = vUv + (vec2(texture(uNoise, vWorld / 260. + uTime * .03).r, texture(uNoise, vWorld / 260. - uTime * .026 + .5).r) - .5) * .035;
  d = field(q); a = smoothstep(-px, px, d); k = clamp(d / w, 0., 1.);
#endif
  float h = sqrt(1. - (1. - k) * (1. - k));
  vec2 g = slope(vUv);
  vec3 n = normalize(vec3(-g * (1. - k) / max(h, .2), .9));
  float rim = pow(1. - k, 2.2);
  float shine = pow(max(0., dot(n, normalize(L + vec3(0., 0., .9)))), 48.);
  float back = pow(max(0., dot(n, -normalize(vec3(L.xy, -.4)))), 3.); // light that has gone through
  c = mix(base, uC[1], k * .16) * (.86 + .16 * back) + rim * mix(base, vec3(1.), .6) * .45 + shine;
#ifdef WATER
  a *= .93 + .07 * rim;
#else
  if (cut) c += smoothstep(.06, .0, min(min(vG.x, 1. - vG.x), min(vG.y, 1. - vG.y))) * .5;
  a *= mix(cut ? .7 : .94, 1., max(rim, shine));
#endif
#elif defined(CHALK)
  float dust = texture(uNoise, vWorld / 96. + fMore.z).g * .6 + texture(uNoise, vWorld * vec2(1., .35) / 240. + fMore.z).r * .55;
  d += (dust - .55) * .03; a = smoothstep(-px, px, d);
  a *= smoothstep(.2, .62, dust + smoothstep(0., .04, d) * .22);
  a = max(a, smoothstep(-.06, .02, d) * .12 * dust);
  c = mix(base, vec3(1.), .12);
#elif defined(PRINT)
  float s = field(vUv - vec2(.03, .035) / cell); // the second colour never quite meets the first
  vec2 p = mat2(.8, .6, -.6, .8) * vWorld / 5.5; float dot2 = length(fract(p) - .5);
  float tone = smoothstep(.5, -.1, vUv.y);
  c = mix(base, uC[2], smoothstep(.08, -.02, dot2 - .42 * (1. - tone)) * .85 * step(.5, uRich));
  float under = smoothstep(-px, px, s) * (1. - a);
  sa = under; sideC = uC[1]; thick = 1.;
#endif
#ifdef METAL
  if (uBright > .5) c = max(c, base * (.8 + .1 * smoothstep(.25, .75, vUv.y))); // a mirror of a dark place is dark, but these are words
#endif
  c = clear(c * uLamp.rgb, base);
  sideC *= uLamp.rgb;
  c = mix(c, uBright > .5 ? min(vec3(1.), c * 1.25 + .12) : c * .8, heat * .7);
#ifdef METAL
  c = mix(c, uGround, fInk.w * .46); // grey already: a word that waits must not sink
#else
  c = mix(c, uGround, fInk.w * .62);
#endif
  sideC = mix(sideC, uGround, fInk.w * .55);
  float all = a + sa * (1. - a);
  o = vec4(c * a + sideC * sa * (1. - a), all) * see;
  o.rgb = mix(o.rgb, uAir.rgb * o.a, uAir.a);
  o *= uSee;
}`;

/** A small sheet of chance that repeats: soft clouds, grains, fibres. */
export function noise() {
  const n = 128;
  const out = new Uint8Array(n * n * 4);
  let s = 12345;
  const next = () => ((s = Math.imul(s ^ (s >>> 13), 0x5bd1e995) + 0x3c6ef372) >>> 8 & 0xffff) / 65535;
  const layer = (cells, wide = cells) => {
    const v = Float32Array.from({ length: cells * wide }, next);
    return (x, y) => {
      const [u, w] = [(x / n) * wide, (y / n) * cells];
      const [i, j] = [Math.floor(u), Math.floor(w)];
      const f = (t) => t * t * (3 - 2 * t);
      const at = (a, b) => v[(b % cells) * wide + (a % wide)];
      const [p, q] = [f(u - i), f(w - j)];
      return (at(i, j) * (1 - p) + at(i + 1, j) * p) * (1 - q) + (at(i, j + 1) * (1 - p) + at(i + 1, j + 1) * p) * q;
    };
  };
  const [a, b, c, d] = [layer(4), layer(9), layer(21), layer(47)];
  const fibre = [layer(64, 6), layer(6, 64)];
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) {
    const i = (y * n + x) * 4;
    out[i] = 255 * (a(x, y) * 0.46 + b(x, y) * 0.3 + c(x, y) * 0.16 + d(x, y) * 0.08);
    out[i + 1] = 255 * next();
    out[i + 2] = 255 * Math.max(fibre[0](x, y), fibre[1](x, y));
    out[i + 3] = 255;
  }
  return out;
}

export class Ink {
  constructor(gl, layers) {
    this.gl = gl;
    this.programs = new Map();
    this.kind = 'paper';
    this.vao = gl.createVertexArray();
    gl.bindVertexArray(this.vao);
    const grid = [];
    for (let j = 0; j <= GRID; j++) for (let i = 0; i <= GRID; i++) grid.push(i / GRID, j / GRID);
    const index = [];
    for (let j = 0; j < GRID; j++) for (let i = 0; i < GRID; i++) {
      const k = j * (GRID + 1) + i;
      index.push(k, k + 1, k + GRID + 1, k + 1, k + GRID + 2, k + GRID + 1);
    }
    this.indices = index.length;
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(grid), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint16Array(index), gl.STATIC_DRAW);
    this.buffer = gl.createBuffer();
    this.room = 0;
    for (let k = 1; k <= SIZE / 4; k++) {
      gl.enableVertexAttribArray(k);
      gl.vertexAttribDivisor(k, 1);
    }
    gl.bindVertexArray(null);
    this.fields = gl.createTexture();
    gl.activeTexture(gl.TEXTURE6);
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, this.fields);
    gl.texStorage3D(gl.TEXTURE_2D_ARRAY, 1, gl.RGBA16F, N, N, layers);
    for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D_ARRAY, k, v);
    this.noise = gl.createTexture();
    gl.activeTexture(gl.TEXTURE7);
    gl.bindTexture(gl.TEXTURE_2D, this.noise);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, 128, 128, 0, gl.RGBA, gl.UNSIGNED_BYTE, noise());
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
  }

  /** What the letters are made of. Its program is built now, so that no frame has to wait for it later. */
  matter(kind) {
    if (!MATTERS.includes(kind)) return;
    this.program(kind);
    this.kind = kind;
  }

  program(kind) {
    if (this.programs.has(kind)) return this.programs.get(kind);
    const { gl } = this;
    const program = gl.createProgram();
    for (const [type, text] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT.replace('300 es\n', `300 es\n#define ${kind.toUpperCase()}\n`)]]) {
      const s = gl.createShader(type);
      gl.shaderSource(s, text);
      gl.compileShader(s);
      gl.attachShader(program, s);
    }
    gl.linkProgram(program);
    const p = { program, at: null };
    this.programs.set(kind, p);
    return p;
  }

  places(p) {
    const { gl } = this;
    if (!gl.getProgramParameter(p.program, gl.LINK_STATUS)) throw new Error(`letters: ${gl.getProgramInfoLog(p.program)} ${gl.getAttachedShaders(p.program).map((s) => gl.getShaderInfoLog(s)).join(' ')}`);
    p.at = Object.fromEntries(['uView', 'uEye', 'uTime', 'uShift', 'uField', 'uNoise', 'uInk', 'uGround', 'uC', 'uLight', 'uRich', 'uBright', 'uPass', 'uShade', 'uBend', 'uAir', 'uLamp', 'uSee'].map((n) => [n, gl.getUniformLocation(p.program, n)]));
  }

  /** The field of one letter, into its layer. */
  glyph(slot, field) {
    const { gl } = this;
    gl.activeTexture(gl.TEXTURE6);
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, this.fields);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.texSubImage3D(gl.TEXTURE_2D_ARRAY, 0, 0, 0, slot, N, N, 1, gl.RGBA, gl.HALF_FLOAT, field);
  }

  /** Draws `n` pieces into whatever is bound. The first `behind` are debris: they lie under everything else, shadows too.
   *  `view` is a column-major matrix, `eye` and `light` are points in the world, `rich` 0..1 what the phone can carry. `bend`: around a pillar; `air`: the haze
   *  before them; `lamp`: the light where they stand, and how much lies under them; `thrown`: only their shadow, as `view` lays it on the ground; `see`: how much of them there is. */
  draw(pieces, n, { behind = 0, view, eye, light, time = 0, ink, ground, colors, rich = 1, shadows = true, bend = FLAT, air = CLEAR, lamp = PLAIN, thrown = false, see = 1 }) {
    if (!n) return;
    const { gl } = this;
    const p = this.program(this.kind);
    gl.useProgram(p.program);
    if (!p.at) this.places(p);
    const u = p.at;
    gl.activeTexture(gl.TEXTURE6);
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, this.fields);
    gl.activeTexture(gl.TEXTURE7);
    gl.bindTexture(gl.TEXTURE_2D, this.noise);
    gl.uniform1i(u.uField, 6);
    gl.uniform1i(u.uNoise, 7);
    gl.uniformMatrix4fv(u.uView, false, view);
    gl.uniform3f(u.uEye, eye[0], eye[1], eye[2]);
    gl.uniform3f(u.uLight, light[0], light[1], light[2]);
    gl.uniform1f(u.uTime, time % 1000);
    gl.uniform3f(u.uInk, ink[0], ink[1], ink[2]);
    gl.uniform3f(u.uGround, ground[0], ground[1], ground[2]);
    gl.uniform3fv(u.uC, colors);
    gl.uniform1f(u.uRich, rich);
    gl.uniform1f(u.uSee, see);
    gl.uniform2f(u.uBend, bend[0], bend[1]);
    gl.uniform4f(u.uAir, air[0], air[1], air[2], air[3]);
    gl.uniform4f(u.uLamp, lamp[0], lamp[1], lamp[2], lamp[3]);
    gl.uniform1f(u.uBright, ink[0] * 0.3 + ink[1] * 0.59 + ink[2] * 0.11 > 0.45 ? 1 : 0);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    gl.bindVertexArray(this.vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
    if (!this.room) {
      this.room = pieces.length;
      gl.bufferData(gl.ARRAY_BUFFER, pieces.byteLength, gl.DYNAMIC_DRAW);
    }
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, pieces, 0, n * SIZE);
    const from = (first) => {
      for (let k = 0; k < SIZE / 4; k++) gl.vertexAttribPointer(k + 1, 4, gl.FLOAT, false, SIZE * 4, first * SIZE * 4 + k * 16);
    };
    const part = (first, count, shade) => {
      if (!count) return;
      from(first);
      if (shade) {
        gl.uniform1i(u.uPass, 0);
        gl.uniform2f(u.uShade, 0.035, 0.055);
        gl.uniform2f(u.uShift, 0, 0);
        gl.drawElementsInstanced(gl.TRIANGLES, this.indices, gl.UNSIGNED_SHORT, 0, count);
      }
      gl.uniform1i(u.uPass, thrown ? 2 : 1);
      gl.uniform2f(u.uShift, 0, 0);
      gl.drawElementsInstanced(gl.TRIANGLES, this.indices, gl.UNSIGNED_SHORT, 0, count);
    };
    part(0, behind, shadows && !thrown);
    part(behind, n - behind, !thrown && lamp[3] > 0);
    gl.bindVertexArray(null);
  }
}
