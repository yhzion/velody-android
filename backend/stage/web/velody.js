// Velody as a living drop of luminous liquid. This file keeps her identity: a body with surface
// tension and inertia, light inside it, a small face with timing, voices that travel through her,
// dancing, budding and merging. Streamed cues decide where she is, how big, what colours, what
// mood, and what she wears or turns into.
//
// The creatures of one stage are simulated here, on the main thread, as a handful of springs, and
// painted together by one fragment shader (the Painter below). What a cue draws for her stays
// real SVG in front of the body; when it covers her, she takes its shape and it shows through
// her as through glass. All lengths of the body are in the units of the cue language: 60 is her skin.
import { AT, Body, LIMBS, PARTED, REST, WHOLE } from './body.js';
import { performStunt } from './encore.js';
import { ready } from './core.js';
import { FACE_DATA, Feeling, KEY, KEYS, lay, Mask, pull, REST as PLAIN, RIG } from './face.js';
import { CELL, flow, formOf, GRID, REACH, relax } from './liquid.js';
import { Tailor, Wardrobe } from './tailor.js';

const TAU = Math.PI * 2;
const SKIN = 60;
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const lerp = (a, b, t) => a + (b - a) * t;
const smooth = (a, b, v) => {
  const x = clamp((v - a) / (b - a), 0, 1);
  return x * x * (3 - 2 * x);
};
const approach = (cur, target, rate, dt) => lerp(cur, target, 1 - Math.exp(-rate * dt));

/** One step of a damped spring held in { x, v }. */
function spring(s, target, w, z, dt) {
  s.v += (w * w * (target - s.x) - 2 * z * w * s.v) * dt;
  s.x += s.v * dt;
}

// ------------------------------------------------------------------ moods

// A mood is only a direction every muscle (face.js) is pulled in, each by its own spring, so moods never switch. Eyes lead, the
// mouth follows, the body arrives last. What she feels at a moment, a mixture of emotions, takes the place of the mood.
const RATE = { brow: [1.1, 0.78], eye: [1.1, 0.8], cheek: [0.7, 0.9], mouth: [0.95, 0.74], body: [0.42, 0.62] }; // [of the speed of the feeling, damping]
const RATES = KEYS.map((k) => RATE[RIG[k][1]]);
const MOODS = Object.fromEntries(Object.entries({
  calm: {},
  happy: { in: 0.35, out: 0.25, lidD: 0.3, size: 1.06, corner: 1, width: 0.45, jaw: 0.36, teeth: 1, blush: 1, light: 0.95, glow: 1, wob: 0.75, pace: 2.3, drop: 0.02 },
  focus: { in: -0.4, out: 0.15, knit: 0.25, lidU: 0.2, lidD: 0.14, corner: 0.05, width: -0.3, press: 0.6, pitch: 0.02, light: 0.85, wob: 0.25, swirl: 0.7, size_: 0.98, wide: -0.012 },
  listen: { in: 0.6, out: 0.45, size: 1.14, corner: 0.4, width: -0.2, blush: 0.65, roll: 0.13, pitch: 0.04, light: 0.62, wob: 0.22, swirl: 0.15, wide: -0.02, pace: 1.3 },
  think: { inL: -0.35, outL: 0, inR: 0.55, outR: 0.85, lidUL: 0.16, cornerL: -0.1, cornerR: 0.2, width: -0.45, round: 0.4, roll: -0.09, light: 0.6, swirl: 2.6, wob: 0.55, pace: 1.4, blush: 0.4 },
  talk: { in: 0.2, out: 0.15, corner: 0.7, width: 0.12, blush: 0.75, light: 0.9, glow: 1, pace: 2 },
  dance: { in: 0.45, out: 0.4, lidD: 0.26, size: 1.08, corner: 1, width: 0.6, jaw: 0.45, teeth: 1, blush: 1, light: 1, glow: 1.15, wob: 0.9, swirl: 1, pace: 2.4 },
  sleepy: { in: 0.1, out: -0.4, lidU: 1, glint: 0, corner: 0.35, width: -0.35, round: 0.4, jaw: 0.05, blush: 0.75, pitch: 0.16, roll: 0.07, light: 0.3, glow: 0.45, wob: 0.14, swirl: 0.1, breath: 0.045, pace: 0.95, wide: 0.085, drop: 0.045 },
  surprise: { in: 1, out: 0.95, lidU: -0.25, size: 1.34, pupil: 0.6, corner: 0, width: -0.35, open: 0.5, jaw: 0.75, round: 1, blush: 0.4, pitch: -0.05, light: 1.05, glow: 1.2, wob: 0.9, wide: -0.04 },
}).map(([name, own]) => [name, pull(Float64Array.from(PLAIN), own)]));

// ------------------------------------------------------------------ skin

const RING = 128; // samples around the outline
const MODES = [2, 3, 4, 5, 6, 7]; // a drop's own vibrations: frequency and damping rise with the mode, as in a real one
const MODE_W = MODES.map((n) => 6.4 * Math.sqrt((n * (n - 1) * (n + 2)) / 8));
const MODE_D = MODES.map((n) => 1.5 + n * n * 0.22);
const COS = MODES.map((n) => Float32Array.from({ length: RING }, (_, i) => Math.cos((n * i * TAU) / RING)));
const SIN = MODES.map((n) => Float32Array.from({ length: RING }, (_, i) => Math.sin((n * i * TAU) / RING)));
// Where along a voice each point of the outline listens (from below, up both sides) and speaks
// (from the cheeks up and down). Both turn round smoothly at their ends, so the skin never creases.
const HEAR = Float32Array.from({ length: RING }, (_, i) => 0.5 - 0.5 * Math.sin((i * TAU) / RING));
const SPEAK = Float32Array.from({ length: RING }, (_, i) => Math.sin((i * TAU) / RING) ** 2);

const WAVE = 32;
const at = (wave, u) => {
  const x = clamp(u, 0, 1) * (WAVE - 1);
  const i = Math.floor(x);
  const f = x - i;
  const a = wave[Math.max(0, i - 1)], b = wave[i], c = wave[Math.min(WAVE - 1, i + 1)], d = wave[Math.min(WAVE - 1, i + 2)];
  return b + 0.5 * f * (c - a + f * (2 * a - 5 * b + 4 * c - d + f * (3 * (b - c) + d - a)));
};

/** A voice as she carries it: the levels she is given, with the corners a liquid would not keep rounded off. */
function follow(wave, levels, level, k) {
  const v = (i) => levels?.[clamp(i, 0, WAVE - 1)] ?? level;
  for (let i = 0; i < WAVE; i++) wave[i] += ((v(i - 2) + 2 * v(i - 1) + 3 * v(i) + 2 * v(i + 1) + v(i + 2)) / 9 - wave[i]) * k;
}

// ------------------------------------------------------------------ forms

const cellAt = (i) => (i + 0.5) * CELL - REACH;
const ROUND = new Float32Array(GRID * GRID * 2);
for (let y = 0, k = 0; y < GRID; y++) {
  for (let x = 0; x < GRID; x++, k += 2) {
    const l = Math.hypot(cellAt(x), cellAt(y));
    ROUND[k] = SKIN - l;
    ROUND[k + 1] = 1 - (l * l) / (SKIN * SKIN);
  }
}

// ------------------------------------------------------------------ painter

const VEC = 13; // vec4 per creature in the shader
const CROWD = 5; // a parent and the children that are attached to it at the same moment
const SLOTS = 16;
const DROPS = 6;
const STROKES = [LIMBS, LIMBS * 3]; // painted at most, by herself and in a crowd; children far down the list go without for that moment

const FRAG = `
precision highp float;
precision highp sampler2DArray;
uniform vec4 uB[N * ${VEC}];
uniform int uCount;
uniform vec4 uDrop[${DROPS}];
uniform int uDrops;
uniform sampler2D uRing;
uniform sampler2DArray uField;
uniform float uT;
uniform float uPx;
layout(std140) uniform Limbs { // in a buffer: a phone has room for 224 uniforms of its own in a program, and a crowd has 180 of these
  vec4 uL[LIMBS * 2]; // strokes of her arms, legs and trunk: from x y z r, to x y z r
  vec4 uS[LIMBS]; // the colour of each, and how much of it is cloth; 2 more for a phalanx, which is slimmer between its joints
  vec4 uG[PARTED * 2]; // which of them lie together, as body.js writes it
};
uniform int uGs;
uniform float uHead; // how near her head is
in vec2 vP;
out vec4 outColor;
#define B(i, k) uB[(i) * ${VEC} + (k)]
const float TAU = 6.2831853;
const vec2 L = vec2(-.47, -.88);

// Cubic B-splines, so that neither the outline nor a form shows its samples.
vec4 spline(float f) {
  float g = 1. - f;
  vec4 w = vec4(g * g * g, 4. - 6. * f * f + 3. * f * f * f, 0., f * f * f) / 6.;
  w.z = 1. - w.x - w.y - w.w;
  return w;
}
float ring(float a, float row) {
  float x = a / TAU * ${RING}. - .5 + .5;
  float i = floor(x);
  vec4 w = spline(x - i);
  float g = w.x + w.y;
  float v = (row + .5) / ${SLOTS + 2}.;
  return texture(uRing, vec2((i - .5 + w.y / g) / ${RING}., v)).r * g
       + texture(uRing, vec2((i + 1.5 + w.w / (1. - g)) / ${RING}., v)).r * (1. - g);
}
float heard(float row, float age) { return texture(uRing, vec2(clamp(1. - age, .01, .99), (row + .5) / ${SLOTS + 2}.)).r; }
vec2 form(vec2 q, float layer) {
  vec2 x = clamp((q / ${REACH * 2}. + .5) * ${GRID}. - .5, 0., ${GRID - 1}.);
  vec2 i = floor(x);
  vec4 wx = spline(x.x - i.x), wy = spline(x.y - i.y);
  vec2 g = vec2(wx.x + wx.y, wy.x + wy.y);
  vec2 a = (i - .5 + vec2(wx.y, wy.y) / g) / ${GRID}.;
  vec2 b = (i + 1.5 + vec2(wx.w, wy.w) / (1. - g)) / ${GRID}.;
  return mix(mix(texture(uField, vec3(b, layer)).rg, texture(uField, vec3(a.x, b.y, layer)).rg, g.x),
             mix(texture(uField, vec3(b.x, a.y, layer)).rg, texture(uField, vec3(a, layer)).rg, g.x), g.y);
}

float dist[N];
vec2 local(int i, vec2 p) {
  vec4 m = B(i, 1);
  vec2 r = p - B(i, 0).xy;
  vec2 at = vec2(m.x * r.x + m.z * r.y, m.y * r.x + m.w * r.y), q = at;
  vec4 aside = B(i, 11), wide = B(i, 12); // how she bends: Body.skin() in body.js, backwards
  vec2 tilt = B(i, 10).yz;
  for (int k = 0; k < 3; k++) {
    float v = q.y / 60., v4 = v * v * v * v, t = .5 - .5 * v / sqrt(sqrt(sqrt(1. + v4 * v4))), g = 1. - t; // around her it ends softly
    vec4 b = vec4(g * g * g, 3. * g * g * t, 3. * g * t * t, t * t * t);
    q.x = (at.x - dot(aside, b)) / dot(wide, b);
    q.y = at.y - mix(tilt.x, tilt.y, t) * q.x;
  }
  return q;
}
// x: depth under the skin in px, y: height of the liquid (1 in the middle of a round body, 0 at its edge)
vec2 creature(int i, vec2 p) {
  vec2 q = local(i, p);
  float l = length(q);
  float s = l * l / 3600.;
  float r = ring(atan(q.y, q.x), B(i, 0).w) * s * 1.35 / (s + .35);
  q /= 1. + r;
  l /= 1. + r;
  vec2 m = B(i, 2).x > .5 ? form(q, B(i, 0).w) : vec2(60. - l, 1. - l * l / 3600.);
  return vec2(m.x * B(i, 0).z, m.y);
}
vec2 join(vec2 a, vec2 b, float k) {
  float h = max(k - abs(a.x - b.x), 0.) / k;
  float g = max(.6 - abs(a.y - b.y), 0.) / .6;
  return vec2(max(a.x, b.x) + h * h * k * .25, max(a.y, b.y) + g * g * .15 * smoothstep(0., .3, h));
}
vec2 body(vec2 p) {
  vec2 m = creature(0, p);
  dist[0] = m.x;
#if N > 1
  float R = 60. * B(0, 0).z;
  for (int i = 1; i < uCount; i++) {
    vec2 c = creature(i, p);
    dist[i] = c.x;
    float bond = B(i, 8).w, r = 60. * B(i, 0).z;
    m = join(m, c, max(1., bond * min(R, r) * .8));
    // the thread of liquid between them, thinnest in the middle
    vec2 a = B(0, 0).xy, b = B(i, 0).xy, ab = b - a;
    float len = length(ab);
    ab /= max(len, 1.);
    float from = R * .8, to = max(from + 1., len - r * .8);
    float s = clamp((dot(p - a, ab) - from) / (to - from), 0., 1.);
    float thick = min(R, r) * .62 * smoothstep(0., .22, bond);
    float pinch = min(thick * (.97 - .95 * bond), (to - from) * .45); // a short thread cannot be a deep notch
    float w = thick * mix(.5, .8, bond) - pinch * (1. - pow(abs(2. * s - 1.), 2.2));
    if (w > 0.) {
      float t = w - length(p - a - ab * mix(from, to, s));
      m = join(m, vec2(t, 1. - (1. - t / w) * (1. - t / w)), w * .9 + 1.);
    }
  }
#endif
  for (int i = 0; i < uDrops; i++) {
    vec4 b = uDrop[i];
    float l = length(p - b.xy) / b.z;
    m = join(m, vec2((1. - l) * b.z, 1. - l * l - max(0., m.x) / b.z * 2.5), b.w); // under her skin a drop is no longer a drop
  }
  return m;
}

vec3 hot(int i) { return mix(B(i, 3).rgb, vec3(1), .55); }

// The liquid itself: coloured currents at different depths, a source of light that lags behind the body.
vec3 inside(int i, vec2 p, vec3 n, float h) {
  vec3 A = B(i, 3).rgb, M = B(i, 4).rgb, C = B(i, 5).rgb;
  vec2 v = local(i, p) / 60.;
  float t = uT * .5 + B(i, 0).w * 7.;
  // The body is a lens: what lies deeper in it looks nearer to the middle and moves less.
  vec2 deep = v * (.74 + .2 * dot(v, v)) - n.xy * .16 * h - B(i, 6).xy;
  float turn = B(i, 3).w - length(deep) * 1.4;
  vec2 w = mat2(cos(turn), sin(turn), -sin(turn), cos(turn)) * deep * 2.1;
  vec2 far = w * .8 + 4.;
  for (int k = 0; k < 3; k++) {
    float j = float(k);
    w += .5 * sin(w.yx * 1.9 + vec2(t + j * 1.7, t * .83 + j * 2.3));
    far += .45 * sin(far.yx * 1.6 + vec2(t * .6 + j * 2.9, j * 1.3 - t * .5));
  }
  float f = .5 + .5 * sin(far.x * 1.2 + far.y);
  float g = .5 + .5 * sin(w.y * 1.6 - w.x * .7 + 1.3);
  vec3 shade = mix(M, C, .35);
  shade = max(vec3(0), mix(vec3(dot(shade, vec3(.3, .59, .11))), shade, 1.7)) * .72; // the depths: same hue, more of it, less light
  vec3 c = mix(mix(shade, C, .35), M, smoothstep(.2, .95, f));
  c = mix(c, A, smoothstep(.45, 1., g) * .6 * smoothstep(0., .6, h));
  c = mix(c, C, smoothstep(.55, 1., 1. - g) * smoothstep(.3, .9, 1. - f) * .55);
  float veil = 1. - abs(sin(w.x * 1.3 - w.y * .9));
  veil *= veil; veil *= veil;
  c += (A * .7 + .3) * veil * (.1 + .25 * f) * h;
  vec2 k = deep - vec2(-.06, -.1);
  float r2 = dot(k, k);
  c = mix(c, hot(i), clamp((exp(-r2 * 8.) * .72 + exp(-r2 * 2.9) * .3) * B(i, 2).z, 0., 1.));
  // thoughts: two sparks circling at different depths
  float think = B(i, 4).w;
  if (think > .01) {
    for (int s = 0; s < 2; s++) {
      float a = uT * (2.7 - float(s) * .8) + float(s) * 2.6;
      vec2 o = vec2(cos(a), sin(a) * .62) * (.62 - float(s) * .16);
      vec2 e = v * .95 - o;
      c += hot(i) * (exp(-dot(e, e) * 110.) * .9 + exp(-dot(e, e) * 16.) * .16) * think;
    }
  }
  // what she has just swallowed, spreading like ink
  vec4 ink = B(i, 7);
  if (ink.w > .01) {
    vec2 e = v - ink.xy + (w - deep * 1.5) * .12;
    c = mix(c, B(i, 8).rgb, ink.w * smoothstep(ink.z, ink.z * .35, length(e)));
  }
  return c;
}

float over(float d) { return smoothstep(-.7, .7, d / uPx); }

// Her limbs and her trunk are rounded strokes at different depths. Every pixel sees the nearest surface, and surfaces that
// are equally near flow into each other. Beyond its edge a stroke falls away steeply, so that joints close smoothly.
struct Flesh { float d, z, at, h, crease, air; vec3 n; vec4 tint; };
const float SOFT = 2.6;
/** How far p is from the line around which some strokes lie. */
float away(int g, vec2 p) {
  vec4 s = uG[g * 2];
  vec2 ab = s.zw - s.xy, ap = p - s.xy;
  return length(ap - ab * clamp(dot(ap, ab) / max(dot(ab, ab), .01), 0., 1.));
}
vec4 bone(vec4 a, vec4 b, float t, float slim) {
  vec4 c = mix(a, b, t);
  c.w *= 1. - slim * t * (1. - t);
  return c;
}
Flesh limbs(vec2 p, float unit) {
  float top = -1e5, sum = 1e-6, d = -1e5, deep = 0., full = -1e5, air = -1e5;
  vec3 last = vec3(1e5, 1e5, -1e5); // where the stroke before ended, and how deep one was inside before the limb it belongs to
  vec4 nh = vec4(0), tint = vec4(0);
  vec2 own = vec2(0); // of what is on top: how far its own edge is, and how much of it is a finger
  for (int g = 0; g < uGs; g++) {
    vec4 part = uG[g * 2 + 1];
    float far = away(g, p);
    air = max(air, part.y - far);
    if (far > part.x) continue;
    for (int i = int(part.z); i < int(part.w); i++) {
      vec4 a = uL[i * 2], b = uL[i * 2 + 1], skin = uS[i];
      float finger = step(1.5, skin.w), slim = .3 * finger;
      skin.w -= 2. * finger;
      vec2 ab = b.xy - a.xy, ap = p - a.xy;
      float L = max(length(ab), .1);
      float t = clamp(dot(ap, ab) / (L * L), 0., 1.);
      vec4 c = bone(a, b, t, slim);
      vec2 e = p - c.xy;
      float q = c.w - length(e), qa = a.w - length(ap), qb = b.w - length(p - b.xy);
      if (qa > q || qb > q) { t = qb > qa ? 1. : 0.; c = qb > qa ? b : a; e = p - c.xy; q = max(qa, qb); } // the thicker end covers more than its own side
      last = vec3(b.xy, finger < .5 && distance(a.xy, last.xy) < .01 ? last.z : d); // a limb goes on without a bulge; the joints of a finger swell a little
      if (q < -5. * unit) continue;
      float lean = (b.z - a.z) / L; // what we see of a stroke that points at us lies nearer to its near end
      c = bone(a, b, clamp(t + sqrt(max(c.w * c.w - dot(e, e), 0.)) * lean / sqrt(1. + lean * lean) / L, 0., 1.), slim);
      e = p - c.xy;
      float l = length(e), x = min(l / c.w, 1.);
      float nz = sqrt(1. - x * x);
      float soft = min(4. * unit, c.w * .54);
      float k = max(soft - abs(last.z - q), 0.) / soft;
      d = max(d, q) + k * k * soft * (.25 - .15 * finger);
      float face = c.z + c.w * nz, z = face + min(q, 0.) * 60.;
      float up = max(z - top, 0.), w = exp((min(z - top, 0.)) / (SOFT * unit));
      float fade = exp(-up / (SOFT * unit));
      top = max(top, z);
      sum = sum * fade + w;
      deep = deep * fade + face * w;
      nh = nh * fade + vec4(e / max(l, .001) * x, nz, 1. - x * x) * w;
      tint = tint * fade + skin * w;
      own = own * fade + vec2(q, finger) * w;
      full = max(full, q);
    }
  }
  nh /= sum;
  own /= sum;
  float crease = own.y * smoothstep(.3, 1.8, (full - own.x) / unit); // the edge of a finger that lies before another one or before the palm
  float silk = smoothstep(0., 9., d / unit);
  nh.w = mix(nh.w, .95, silk * .83);
  nh.xy *= 1. - .55 * silk;
  return Flesh(d, top, deep / sum, clamp(nh.w, 0., 1.), crease, air, normalize(nh.xyz + vec3(0, 0, 1e-4)), tint / sum);
}
/** How much of the light the nearer limbs keep from a surface at depth z. */
float shaded(vec2 p, float z, float unit) {
  float s = 1.;
  for (int g = 0; g < uGs; g++) {
    vec4 part = uG[g * 2 + 1];
    if (away(g, p) > part.x) continue;
    for (int i = int(part.z); i < int(part.w); i++) {
      vec4 a = uL[i * 2], b = uL[i * 2 + 1];
      vec2 ab = b.xy - a.xy, ap = p + vec2(-1.5, -2.5) * unit - a.xy;
      float t = clamp(dot(ap, ab) / max(dot(ab, ab), .01), 0., 1.);
      vec4 c = mix(a, b, t);
      s = min(s, 1. - .55 * smoothstep(-6. * unit, 1. * unit, c.w - length(ap - ab * t)) * smoothstep(5. * unit, 13. * unit, c.z + c.w * .6 - z));
    }
  }
  return s;
}
/** The liquid of the limbs: both arms have one colour, both legs one; near and far differ by light alone. */
vec3 vein(Flesh f, float unit, float inner) {
  vec3 c = f.tint.rgb;
  vec3 full = max(vec3(0), mix(vec3(dot(c, vec3(.3, .59, .11))), c, 1.5));
  vec3 wet = mix(mix(full * .85, c, smoothstep(.1, .8, f.h)), mix(c, vec3(1), .6), f.h * f.h * f.h * .45 * B(0, 2).z);
  c = mix(wet, c * (.66 + .4 * f.h), f.tint.a);
  c = mix(c, full * .42, .8 * smoothstep(.62, .1, f.h) * inner); // before her body it has a dark edge
  c = mix(c, full * .45, .75 * smoothstep(.85, .2, f.h) * f.crease);
  return mix(c, full * .5, .72 * smoothstep(4., -36., f.at / unit));
}

void main() {
  vec2 p = vP;
  vec2 m = body(p);
  float R = 60. * B(0, 0).z;
  float unit = B(0, 10).x; // pixels per unit of her figure
  Flesh f = limbs(p, unit);
  float drop = m.x;
  { // the drop and the limbs have one outline
    float k = max(5. * unit - abs(m.x - f.d), 0.) / (5. * unit);
    m.x = max(m.x, f.d) + k * k * unit * 1.25;
  }
  float air = max(drop, f.air); // from where the light around her is reckoned
  vec4 o = vec4(0);

  // ---- around her: light, and the voices on their way
  if (m.x < uPx) {
    for (int i = 0; i < uCount; i++) {
      float D = max(0., -(i == 0 ? air : dist[i])) / (60. * B(i, 0).z) * B(i, 6).w;
      if (D > 1.15) continue;
      vec3 A = B(i, 3).rgb, M = B(i, 4).rgb, C = B(i, 5).rgb;
      float edge = smoothstep(1.12, .45, D);
      float a = exp(-D * 4.2) * .5 * edge * B(i, 2).w;
      vec4 h = vec4(mix(C, M, .35) * a, a * .72);
      float s = .4 + .6 * D / 1.1;
      float listen = B(i, 5).w, speak = B(i, 6).z;
      if (listen > .01) { // fine threads closing in on her
        float v = heard(${SLOTS}., 1. - s);
        float line = .5 + .5 * cos(TAU * (s * 11. + uT * 1.9));
        float w = smoothstep(.9, 1., line), sh = smoothstep(.72, .95, line);
        float k = smoothstep(.02, .55, v) * edge * listen;
        h = mix(h, vec4(C * .42, 1.), sh * k * .75);
        h = mix(h, vec4(mix(A, vec3(1), .35), 1.), w * k * .95);
      }
      if (speak > .01) { // broad swells leaving her
        float v = heard(${SLOTS + 1}., s);
        float k = v * v * (3. - 2. * v) * edge * speak;
        float swell = .55 + .45 * cos(TAU * (s * 3.4 - uT * 1.5));
        k *= swell * .9 * exp(-D * .8);
        h = vec4(mix(C, mix(M, vec3(1), .3), swell * exp(-D * 1.6)) * k, k * .88) + h * (1. - k * .88); // enough matter in it to keep its colour on white
      }
      o = h + o * (1. - h.a);
    }
  }

  // ---- her
  vec2 e = vec2(1.1 * B(0, 0).z, 0), mx = vec2(0), my = vec2(0);
  if (m.x > -4. * uPx) { mx = body(p + e.xy); my = body(p + e.yx); }
  if (abs(m.x) < 4. * uPx && f.d < m.x) m.x /= clamp(length(vec2(mx.x, my.x) - drop) / e.x, .4, 2.5); // where she is stretched her edge stays as fine
  float cover = over(m.x);
  if (cover > .0) {
    float d0[N];
    for (int i = 0; i < uCount; i++) d0[i] = dist[i];
    float front = uHead + R * sqrt(clamp(m.y, 0., 1.)) + min(drop, 0.) * 60.;
    float mine = smoothstep(-2.2, 2.2, (front - f.z) / unit); // the drop is nearer than any limb
    vec2 slope = vec2(mx.y, my.y) - m.y;
    vec3 n = vec3(-slope / e.x * R * .5, 0);
    float len = length(n.xy);
    n.xy *= min(1., .999 / max(len, .001));
    n.z = sqrt(max(0., 1. - dot(n.xy, n.xy)));
    float h = sqrt(clamp(m.y, 0., 1.));

    vec3 c = vec3(0), A = vec3(0), M = vec3(0), C = vec3(0);
    float sum = 0., glass = 0., own[N];
    for (int i = 0; i < uCount; i++) {
      own[i] = exp(clamp((d0[i] - drop) / (R * .15), -20., 0.)) + 1e-6;
      sum += own[i];
    }
    float flash = 0.;
    for (int i = 0; i < uCount; i++) {
      float w = own[i] / sum;
      if (w < .004) continue;
      vec3 k = inside(i, p, n, h);
      float s = .4 * sqrt(clamp(1. - m.y, 0., 1.));
      float listen = B(i, 5).w, speak = B(i, 6).z;
      if (listen > .01) {
        float v = heard(${SLOTS}., 1. - s), line = .5 + .5 * cos(TAU * (s * 11. + uT * 1.9));
        k = mix(k, hot(i), listen * smoothstep(.1, .8, v) * (.25 + .45 * smoothstep(.75, 1., line)) * (.35 + .65 * h));
      }
      if (speak > .01) {
        float v = heard(${SLOTS + 1}., s);
        k = mix(k, hot(i), speak * v * v * .8);
      }
      c += k * w;
      A += B(i, 3).rgb * w;
      M += B(i, 4).rgb * w;
      C += B(i, 5).rgb * w;
      glass += B(i, 2).y * w;
      // a ring of light running through her from where something entered
      vec4 rip = B(i, 9);
      if (rip.w > .01) {
        float q = (length(local(i, p) / 60. - rip.xy) - rip.z) / .13;
        flash += exp(-q * q) * rip.w * w;
      }
    }
    if (mine < 1.) {
      c = mix(vein(f, unit, smoothstep(0., 5. * unit, drop)), c, mine);
      n = normalize(mix(f.n, n, mine) + vec3(0, 0, 1e-4));
      h = mix(sqrt(f.h), h, mine);
      glass *= mine;
    }
    vec3 white = mix(A, vec3(1), .6);
    // Towards the edge light has come a longer way through her: deeper and purer in colour, never grey.
    vec3 deep = mix(C, M, .4);
    vec3 pure = clamp(mix(vec3(dot(deep, vec3(.3, .59, .11))), deep, 1.9), 0., 1.);
    c = mix(mix(c, pure, .4 + .3 * mine) * .9, c, smoothstep(.05, .72, h));
    float back = max(0., dot(n.xy, -L));
    float bounce = smoothstep(.35, .95, back) * smoothstep(1., .8, length(n.xy)); // light gathered on the far side
    c = mix(c, white, bounce * .5);
    float rim = pow(1. - n.z, 2.2);
    float lit = rim * (.18 + .82 * max(0., dot(n.xy, L)));
    c = mix(c, white, lit * .75);
    c = mix(c, white, clamp(flash, 0., 1.) * .7);
    vec3 H = normalize(vec3(L * .62, 1.));
    float sp = dot(n, H);
    float spec = smoothstep(.7, 1., sp) * .16;
    vec2 win = mat2(.88, -.47, .47, .88) * (n.xy - L * .68); // a soft window, bent along the skin
    win.y -= win.x * win.x * .55;
    float pane = length(win / vec2(.3, .115));
    spec += smoothstep(1., .55, pane) * (.62 + .3 * smoothstep(.06, -.09, win.y));
    spec += smoothstep(1., .3, length((n.xy - vec2(-.66, -.3)) / .06)) * .75;
    spec *= mix(.21, 1., mine);
    c = mix(c, vec3(1), clamp(spec, 0., 1.));
    float seen = mix(f.at, front, mine);
    float dim = shaded(p, seen, unit) * mix(1. - .4 * smoothstep(-7. * unit, 0., drop) * smoothstep(2. * unit, 8. * unit, front - min(drop, 0.) * 60. - f.at), 1., mine);
    c = mix(pure * .5, c, dim); // a shadow in her is a deeper colour, never grey
    float a = mix(1., clamp(.05 + rim * .6 + bounce * .14 + spec + flash * .4, 0., 1.), glass);
    a *= cover;
    o = vec4(c * a, a) + o * (1. - a);
  }
  float noise = fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453) - .5;
  o.rgb += noise / 255. * step(.002, o.a);
  outColor = o;
}`;

const VERT = `
uniform vec4 uBox;
uniform vec4 uView; // the part of the stage that the canvas shows
out vec2 vP;
void main() {
  vP = mix(uBox.xy, uBox.zw, vec2(gl_VertexID & 1, gl_VertexID >> 1));
  gl_Position = vec4((vP - uView.xy) / uView.zw * vec2(2, -2) + vec2(-1, 1), 0, 1);
}`;

/** Paints every creature of one stage on one canvas, right after the last of them has moved. */
export const PICTURE = 768; // points on a side of the picture of her in a space, and the size of the stage she then believes to be on
export class Painter {
  static of(root) {
    return (Painter.all ??= new WeakMap()).get(root) ?? new Painter(root);
  }

  /** For the stage of an answer it paints on a canvas over the page; with a `gl` into a picture that belongs to a space (take.js). */
  constructor(root, gl = null) {
    this.root = root;
    this.crowd = new Set();
    this.slots = new Array(SLOTS).fill(null);
    this.rings = new Float32Array(RING * (SLOTS + 2));
    this.uniforms = new Float32Array(CROWD * VEC * 4);
    this.strokes = new Float32Array((STROKES[1] + LIMBS) * 8);
    this.paints = new Float32Array((STROKES[1] + LIMBS) * 4);
    this.boxes = new Float32Array(4);
    this.parts = new Float32Array((STROKES[1] / LIMBS) * PARTED * 8);
    this.time = 0;
    this.fine = 2;
    this.box = { x: 0, y: 0, w: 0, h: 0 };
    if (gl) {
      this.gl = gl;
      [this.w, this.h, this.dpr] = [PICTURE, PICTURE, 1];
      this.box = { x: 0, y: 0, w: PICTURE, h: PICTURE };
      this.build();
      return;
    }
    Painter.all.set(root, this);
    this.canvas = document.createElement('canvas');
    this.canvas.style.cssText = 'position:absolute;left:0;top:0;pointer-events:none;will-change:transform';
    root.after(this.canvas);
    this.gl = this.canvas.getContext('webgl2', { alpha: true, antialias: false, depth: false, stencil: false, powerPreference: 'low-power' });
    this.build();
    this.canvas.addEventListener('webglcontextlost', (e) => {
      e.preventDefault(); // Android takes the context away in the background; ask for it back
      this.lost = true;
    });
    this.canvas.addEventListener('webglcontextrestored', () => {
      this.build();
      for (const v of this.crowd) v.formChanged = v.form != null;
    });
    new ResizeObserver(([e]) => this.resize(e.contentRect.width, e.contentRect.height)).observe(root.parentNode);
    this.blind = 0;
    setInterval(() => this.revive(), 10000);
  }

  /** After a crash of the graphics the browser refuses them to this page for a while and never offers them again. Once it
   *  would give them, a new page has everything back: her body, the 3D things, and none of the old memory. */
  revive() {
    this.blind = document.hidden || (this.gl && !this.gl.isContextLost()) ? 0 : this.blind + 1;
    if (this.blind > 1 && document.createElement('canvas').getContext('webgl2')) location.reload(); // a short loss mends itself
  }

  /** The browser paints a canvas that has lost its picture white, over everything beneath it. */
  set lost(is) {
    this.dark = is;
    if (this.canvas) this.canvas.style.visibility = is ? 'hidden' : '';
  }

  get lost() {
    return this.dark;
  }

  build() {
    const gl = this.gl;
    this.lost = !gl; // without WebGL2 she has no body to be seen; everything else on the stage goes on
    if (this.lost) return;
    this.parallel = gl.getExtension('KHR_parallel_shader_compile');
    this.programs = [1, CROWD].map((n) => {
      const program = gl.createProgram();
      for (const [type, src] of [[gl.VERTEX_SHADER, VERT], [gl.FRAGMENT_SHADER, `#define N ${n}\n#define LIMBS ${STROKES[n > 1 ? 1 : 0]}\n#define PARTED ${(STROKES[n > 1 ? 1 : 0] / LIMBS) * PARTED}\n${FRAG}`]]) {
        const s = gl.createShader(type);
        gl.shaderSource(s, `#version 300 es\n${src}`);
        gl.compileShader(s);
        gl.attachShader(program, s);
      }
      gl.linkProgram(program);
      return { program, at: null };
    });
    gl.bindBuffer(gl.UNIFORM_BUFFER, (this.limbs = gl.createBuffer()));
    gl.bufferData(gl.UNIFORM_BUFFER, STROKES[1] * 48 + this.parts.byteLength, gl.DYNAMIC_DRAW);
    this.mask = new Mask(gl, this.parallel);
    this.tailor = new Tailor(gl, this.parallel);
    const texture = (unit, kind) => {
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.bindTexture(kind, gl.createTexture());
      gl.texParameteri(kind, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(kind, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(kind, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    };
    texture(0, gl.TEXTURE_2D);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.R16F, RING, SLOTS + 2);
    texture(1, gl.TEXTURE_2D_ARRAY);
    gl.texParameteri(gl.TEXTURE_2D_ARRAY, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texStorage3D(gl.TEXTURE_2D_ARRAY, 1, gl.RG16F, GRID, GRID, SLOTS);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    if (this.canvas) return;
    gl.activeTexture(gl.TEXTURE10);
    gl.bindTexture(gl.TEXTURE_2D, (this.picture = gl.createTexture()));
    for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, PICTURE, PICTURE);
    gl.bindFramebuffer(gl.FRAMEBUFFER, (this.into = gl.createFramebuffer()));
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.picture, 0);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  /** The shader is compiled beside the page; until it is there nothing waits for it. */
  ready(p) {
    if (p.at) return true;
    const gl = this.gl;
    if (this.parallel && !gl.getProgramParameter(p.program, this.parallel.COMPLETION_STATUS_KHR)) return false;
    if (!gl.getProgramParameter(p.program, gl.LINK_STATUS)) {
      this.lost = true; // this graphics card cannot paint her: said once, then the stage goes on without her body
      throw new Error(gl.getAttachedShaders(p.program).map((s) => gl.getShaderInfoLog(s)).join('\n') + gl.getProgramInfoLog(p.program));
    }
    p.at = Object.fromEntries(['uB', 'uCount', 'uDrop', 'uDrops', 'uRing', 'uField', 'uT', 'uPx', 'uBox', 'uView', 'uGs', 'uHead'].map((n) => [n, gl.getUniformLocation(p.program, n)]));
    gl.useProgram(p.program);
    gl.uniform1i(p.at.uRing, 0);
    gl.uniform1i(p.at.uField, 1);
    gl.uniformBlockBinding(p.program, gl.getUniformBlockIndex(p.program, 'Limbs'), 0);
    return true;
  }

  resize(w, h) {
    this.w = w;
    this.h = h;
    this.box.w = 0;
    if (this.time) this.request(this.time);
  }

  /** Pixels of her body per pixel of the page. */
  refine(fine) {
    if (fine === this.fine) return;
    this.fine = fine;
    this.box.w = 0;
  }

  /** The canvas is only as large as what is on it: a sheet over the whole screen would be blended in every frame. But another size means
   *  new surfaces, and a dancer is wide in one beat and tall in the next: so it grows at once to what holds both, and shrinks only
   *  when it has been much too large for a long while. */
  frame([x0, y0, x1, y1]) {
    const { box, gl } = this;
    const [w, h] = [x1 - x0, y1 - y0].map((v) => Math.ceil((v + 24) / 64) * 64);
    const fits = box.w >= Math.min(w, x1 - x0 + 2) && box.h >= Math.min(h, y1 - y0 + 2);
    if (fits && box.w * box.h <= 2.4 * w * h) this.loose = this.time;
    const shrinks = this.time - (this.loose ?? this.time) > 5;
    if (!fits || shrinks || !box.w) {
      // Stretched wide or tall she is painted a little coarser, so that a picture never costs more than that of the round drop.
      let round = 0;
      for (const v of this.crowd) round += 27 * v.pos.r ** 2;
      this.dpr = Math.min(devicePixelRatio, this.fine) * clamp(Math.sqrt(round / (w * h)), 0.8, 1);
      [box.w, box.h] = shrinks || w * h > 2.4 * box.w * box.h ? [w, h] : [Math.max(w, box.w), Math.max(h, box.h)];
      this.canvas.width = Math.round(box.w * this.dpr);
      this.canvas.height = Math.round(box.h * this.dpr);
      this.canvas.style.width = `${box.w}px`;
      this.canvas.style.height = `${box.h}px`;
      gl.viewport(0, 0, this.canvas.width, this.canvas.height);
      this.loose = this.time;
    }
    const at = (v) => Math.round(v * devicePixelRatio) / devicePixelRatio; // on whole pixels of the screen
    box.x = at((x0 + x1 - box.w) / 2);
    box.y = at((y0 + y1 - box.h) / 2);
    this.canvas.style.transform = `translate(${box.x}px, ${box.y}px)`;
  }

  /** In a space: how large she stands on the screen, against her size in the picture. She is painted a little larger than that and no more; the picture
   *  grows at once and shrinks late, so that it does not change with every step she takes. */
  seen(size) {
    if (size > this.dpr || size < this.dpr - 0.2) this.dpr = clamp(Math.ceil(size * 8) / 8, 0.25, 1);
  }

  join(v) {
    if (this.canvas && !this.lost) this.canvas.style.visibility = '';
    this.crowd.add(v);
    v.slot = Math.max(0, this.slots.indexOf(null));
    this.slots[v.slot] = v;
    v.rim = this.rings.subarray(v.slot * RING, (v.slot + 1) * RING);
  }

  leave(v) {
    if (this.canvas && this.crowd.size === 1) this.canvas.style.visibility = 'hidden'; // nobody is on it
    this.crowd.delete(v);
    this.slots[v.slot] = null;
  }

  /** Called by every creature as it moves; the picture is made once, before the browser paints. */
  request(t) {
    this.time = t;
    if (this.asked || !this.canvas) return; // whoever owns the space says when
    this.asked = true;
    queueMicrotask(() => {
      this.asked = false;
      this.paint();
    });
  }

  paint() {
    const gl = this.gl;
    if (this.lost || !this.w || !this.ready(this.programs[0]) || !this.mask.ready()) return;
    this.tailor.sew();
    gl.activeTexture(gl.TEXTURE1);
    for (const v of this.crowd) {
      if (!v.formChanged) continue;
      gl.texSubImage3D(gl.TEXTURE_2D_ARRAY, 0, 0, 0, v.slot, GRID, GRID, 1, gl.RG, gl.FLOAT, v.form);
      v.formChanged = false;
    }
    gl.activeTexture(gl.TEXTURE0);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, RING, SLOTS + 2, gl.RED, gl.FLOAT, this.rings);
    const all = this.around(this.crowd);
    all[2] = Math.max(all[2], all[0] + 1);
    all[3] = Math.max(all[3], all[1] + 1);
    if (this.canvas) this.frame(all);
    else {
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.into);
      gl.viewport(0, 0, PICTURE * this.dpr, PICTURE * this.dpr);
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      gl.clearColor(0, 0, 0, 0);
      this.painted = true;
    }
    gl.clear(gl.COLOR_BUFFER_BIT);

    const together = new Map();
    const several = this.ready(this.programs[1]);
    for (const v of this.crowd) {
      const host = v.bond > 0 && several && v.host;
      if (host && !(host.bond > 0) && together.get(host)?.length < CROWD) together.get(host).push(v);
      else together.set(v, [v]);
    }
    for (const group of together.values()) this.draw(group);
  }

  /** What some of them cover together, as far as it is on the stage: with all they wear, or their `flesh` alone. */
  around(group, what = 'box') {
    const box = this.boxes;
    box[0] = box[1] = 1e9;
    box[2] = box[3] = -1e9;
    for (const v of group) for (let i = 0; i < 4; i++) box[i] = i < 2 ? Math.min(box[i], v[what][i]) : Math.max(box[i], v[what][i]);
    box[0] = Math.max(0, box[0]);
    box[1] = Math.max(0, box[1]);
    box[2] = Math.min(this.w, box[2]);
    box[3] = Math.min(this.h, box[3]);
    return box;
  }

  draw(group) {
    const gl = this.gl;
    const { program, at: u } = this.programs[group.length > 1 ? 1 : 0];
    const box = this.around(group, 'flesh');
    if (box[0] >= box[2] || box[1] >= box[3]) return;
    const most = STROKES[group.length > 1 ? 1 : 0];
    let limbs = 0, parts = 0;
    group.forEach((v, i) => {
      this.uniforms.set(v.data, i * VEC * 4);
      const { count, strokes, paint, part } = v.body;
      if (!count || limbs + count > most) return;
      this.strokes.set(strokes, limbs * 8); // more than there are; the rest is not read
      this.paints.set(paint, limbs * 4);
      for (let k = 0; k < v.body.parts * 8; k++) this.parts[parts++] = part[k] + (k % 8 > 5 ? limbs : 0);
      limbs += count;
    });
    for (const v of group) v.wardrobe.behind(gl, this);
    gl.useProgram(program);
    gl.uniform4fv(u.uB, this.uniforms, 0, group.length * VEC * 4);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, this.limbs);
    if (limbs) {
      gl.bufferSubData(gl.UNIFORM_BUFFER, 0, this.strokes, 0, limbs * 8);
      gl.bufferSubData(gl.UNIFORM_BUFFER, most * 32, this.paints, 0, limbs * 4);
      gl.bufferSubData(gl.UNIFORM_BUFFER, most * 48, this.parts, 0, parts);
    }
    gl.uniform1i(u.uGs, parts / 8);
    gl.uniform1f(u.uHead, group[0].body.at.head.z * group[0].data[40]);
    gl.uniform1i(u.uCount, group.length);
    const drops = group[0].drops;
    gl.uniform1i(u.uDrops, drops.length);
    if (drops.length) gl.uniform4fv(u.uDrop, drops.flatMap((d) => [d.x, d.y, Math.max(0.5, d.r), d.r * 1.6 + 1]));
    gl.uniform1f(u.uT, this.time % 1000);
    gl.uniform1f(u.uPx, 1 / this.dpr);
    gl.uniform4fv(u.uBox, box);
    gl.uniform4f(u.uView, this.box.x, this.box.y, this.box.w, this.box.h);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    for (const v of group) this.mask.draw(v, this.time, this.dpr, this.box);
    for (const v of group) v.wardrobe.front(gl, this);
  }
}

// ------------------------------------------------------------------ what she wears or becomes

const NS = 'http://www.w3.org/2000/svg';
const pad = document.createElement('canvas');
const FINE = 3; // drawn finer than the grid, so that edges fall between its cells
pad.width = pad.height = GRID * FINE;
const ink = pad.getContext('2d', { willReadFrequently: true });

/** How much of each cell a drawing covers, seen still, at its first moment. */
async function coverOf(node, stage) {
  const cs = getComputedStyle(stage);
  const vars = ['--c1', '--c2', '--c3', '--c4', '--c5', '--ink'].map((n) => `${n}:${cs.getPropertyValue(n)}`).join(';');
  const img = new Image();
  img.src = `data:image/svg+xml,${encodeURIComponent(
    `<svg xmlns="${NS}" width="${GRID * FINE}" height="${GRID * FINE}" viewBox="${-REACH} ${-REACH} ${REACH * 2} ${REACH * 2}" style="${vars.replace(/["<&]/g, '')}">${new XMLSerializer().serializeToString(node)}</svg>`)}`;
  await img.decode();
  ink.clearRect(0, 0, GRID * FINE, GRID * FINE);
  ink.drawImage(img, 0, 0);
  const px = ink.getImageData(0, 0, GRID * FINE, GRID * FINE).data;
  const cover = new Float32Array(GRID * GRID);
  for (let y = 0, i = 3; y < GRID * FINE; y++) {
    const row = Math.floor(y / FINE) * GRID;
    for (let x = 0; x < GRID * FINE; x++, i += 4) if (px[i] > 127) cover[row + Math.floor(x / FINE)] += 1 / (FINE * FINE); // light is no matter
  }
  return cover;
}
/** How much two drawings have in common, 0..1. */
function alike(a, b) {
  let both = 0;
  let any = 0;
  for (let i = 0; i < a.length; i++) {
    both += Math.min(a[i], b[i]);
    any += Math.max(a[i], b[i]);
  }
  return both / (any || 1);
}
const cell = (x, y) => Math.floor((y + REACH) / CELL) * GRID + Math.floor((x + REACH) / CELL);
const FACE = [[-17, -3], [17, -3], [0, 12]];

/** A drawing over her body on its own compositor layer: it moves with her without being painted again. */
function sheet(node, before) {
  const s = document.createElementNS(NS, 'svg');
  s.setAttribute('viewBox', '-100 -100 200 200');
  s.style.cssText = 'position:absolute;left:0;top:0;overflow:visible;pointer-events:none;will-change:transform;opacity:0';
  s.append(node);
  before.parentNode.insertBefore(s, before);
  return s;
}

/** Soft light drawn across her face belongs behind her: it gets a sheet of its own there. */
function aura(front, painter) {
  const covers = (el) => {
    const own = el.getCTM();
    if (!own || !(own.a * own.d - own.b * own.c)) return false; // folded up to nothing at this moment
    const m = own.inverse();
    const top = front.ownerSVGElement.getCTM();
    return FACE.every(([x, y]) => el.isPointInFill(new DOMPoint(x, y).matrixTransform(m.multiply(top))));
  };
  const shapes = 'path,circle,ellipse,rect,polygon';
  const all = [...front.querySelectorAll(shapes)];
  const behind = all.map((el) => getComputedStyle(el).fill !== 'none' && !el.closest('defs,clipPath,mask,pattern') && covers(el));
  if (!behind.includes(true)) return null;
  const copy = front.cloneNode(true);
  [...copy.querySelectorAll(shapes)].forEach((el, i) => !behind[i] && el.style.setProperty('visibility', 'hidden'));
  for (const el of copy.querySelectorAll('text,line,polyline,image,use')) el.style.setProperty('visibility', 'hidden');
  all.forEach((el, i) => behind[i] && el.style.setProperty('visibility', 'hidden'));
  return sheet(copy, painter.canvas);
}

// ------------------------------------------------------------------ the creature

const random = (seed) => () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const hash = (s) => [...s].reduce((h, c) => Math.imul(h ^ c.charCodeAt(0), 16777619), 2166136261);

/** Children are not small copies: each is built and moves a little differently, and stays that way. */
function characterOf(id, child) {
  if (!child) return { eyes: 1, apart: 1, low: 0, mouth: 1, cheek: 1, quick: 1, wide: 0, drop: 0, square: 0, tilt: 0 };
  const r = random(hash(id));
  const build = [[-0.05, 0.02, 0], [0.055, 0.01, 0], [0, 0.05, 0], [0, 0, -0.035], [0.02, -0.035, 0]][Math.floor(r() * 5)];
  return { eyes: lerp(1.08, 1.32, r()), apart: lerp(0.86, 1.2, r()), low: lerp(1, 6, r()), mouth: lerp(0.65, 0.95, r()), cheek: lerp(0.8, 1.7, r()),
    quick: lerp(1.1, 1.6, r()), wide: build[0], drop: build[1], square: build[2], tilt: lerp(-0.08, 0.08, r()) };
}

export class Velody {
  constructor(root, id, { palette = ['#9fe8ff', '#b8a6ff', '#ff9ec7'], parent = null } = {}) {
    this.id = id;
    this.parent = parent;
    this.painter = Painter.of(root);
    this.painter.join(this);
    this.char = characterOf(id, parent);
    this.rand = random(hash(id) ^ 77);

    this.pos = { x: 0, y: 0, r: 0 }; // where her middle is, for whoever needs to know
    this.target = { x: 0, y: 0, r: SKIN };
    this.vel = { x: 0, y: 0, r: 0 };
    this.at = { x: 0, y: 0 }; // where she is painted: pos plus hops and dance
    this.body = new Body();
    this.frameM = new Float64Array(4); // from her units to the stage: her body, and her head with all she wears on it
    this.roundM = new Float64Array(4);
    this.headM = new Float64Array(4);
    this.facing = { yaw: 0, pitch: 0 }; // where her body turns her face
    this.under = REST.slice(); // what she does by herself, under `act`
    this.box = new Float32Array(4); // what is painted of her, with the light around her
    this.act = null; // a pose that lies over whatever else she does: { pose, armL, armR, legs, trunk, head, shapeL, shapeR, scaleL, scaleR }
    this.limbs = { armL: 0, armR: 0, legs: 0 }; // what has grown out of the drop, 0..1: none, except in a song or where a moment needs it
    this.data = new Float32Array(VEC * 4); // as the shader reads her

    this.mood = 'calm';
    this.shape = 0.35;
    this.pose = Float64Array.from(MOODS.calm);
    this.poseV = new Float64Array(KEYS.length);
    this.feeling = new Feeling(this.rand);
    this.wardrobe = new Wardrobe(this);
    this.held = null; // whoever draws what is in her hand: { draw(wardrobe) }
    this.flesh = new Float32Array(4); // what she covers without the things she wears
    this.face = new Float32Array(FACE_DATA); // as its shader reads it
    this.spot = new Float64Array(4);
    this.how = { k: 1, small: 1, apart: 17.5, low: this.char.low, eyes: this.char.eyes, mouth: this.char.mouth, cheek: 1, lid: 0, joy: 0, out: 1, yaw: 0, pitch: 0, lips: { k: 0, jaw: 0, width: 0, round: 0, teeth: 0, open: 0 } };
    this.setPalette(palette);
    this.color = (parent ? parent.color : this.targetColor).map((c) => c.slice());

    this.modes = MODES.map(() => ({ a: { x: 0, v: 0 }, b: { x: 0, v: 0 } }));
    this.squash = { x: 0, v: 0 };
    this.shear = { x: 0, v: 0 };
    this.slosh = { x: { x: 0, v: 0 }, y: { x: 0, v: 0 } };
    this.swell = { x: 0, v: 0 };
    this.hop = { y: 0, v: 0 };
    this.head = { yaw: { x: 0, v: 0 }, pitch: { x: 0, v: 0 } };
    this.eyes = { yaw: { x: 0, v: 0 }, pitch: { x: 0, v: 0 } };
    this.nest = { x: { x: 0, v: 0 }, y: { x: 0, v: 0 }, k: { x: 1, v: 0 } }; // where the face sits in a form
    this.nestAt = [0, 0, 1];
    this.turn = 0;
    this.spin = 0;
    this.lit = 0;
    this.drops = [];
    this.ink = { x: 0, y: 0, r: 0, a: 0, color: [1, 1, 1] };
    this.ripple = { x: 0, y: 0, r: 0, a: 0 };

    this.blink = -1;
    this.blinkAt = 1 + this.rand() * 3;
    this.gaze = { yaw: 0, pitch: 0, until: 0 };
    this.delight = { x: 0, until: 0 };
    this.nod = { x: 0, v: 0 };
    this.groove = 0;
    this.dancer = null;
    this.interim = 0;
    this.dances = 0; // how much of the choreography is in her, 0..1
    this.stepping = false; // whether `under` is out of it
    this.moves = [1, 0, 0, 0];
    this.time = 0;

    this.mic = new Float32Array(WAVE);
    this.own = new Float32Array(WAVE);
    this.said = null;
    this.meant = null; // what she feels about the words she is going to say
    this.strikes = []; // of a gesture, still to come
    this.listen = 0;
    this.speak = 0;
    this.mouthing = 0;

    this.form = null; // her outline as a field while it is not a plain drop
    this.glass = 0;
    this.worn = []; // sheets she has on
    this.old = []; // and those on their way out

    this.bond = 0;
    this.born = null;
    this.leaving = null;
    this.alive = true;
  }

  /** From one stage to another: she takes her place there at once. */
  into(painter, x, y, r) {
    this.painter.leave(this);
    this.body.view = this.spin = 0;
    this.stunt = null;
    this.painter = painter;
    painter.join(this);
    this.formChanged = this.form != null;
    this.drops.length = 0;
    this.place(x, y, r, true);
  }

  // ---- what the stage asks of her

  setPalette(p, now = false) {
    this.palette = p.slice(0, 3);
    while (this.palette.length < 3) this.palette.push(this.palette[this.palette.length - 1] || '#ffffff');
    this.targetColor = this.palette.map(hex);
    // The face is dark, so the light behind it may never be: a dark first colour still glows.
    this.targetColor = this.targetColor.map((c, i) => glowing(c, [0.66, 0.36, 0.2][i]));
    if (now) this.color = this.targetColor.map((c) => c.slice());
  }

  place(x, y, r, immediate = false) {
    const far = Math.hypot(x - this.target.x, y - this.target.y);
    this.target = { x, y, r };
    if (immediate || this.pos.r === 0) {
      this.pos = { x, y, r: immediate ? r : 0.01 };
      this.vel = { x: 0, y: 0, r: 0 };
    } else if (far > this.pos.r * 0.8 && this.born == null) {
      // She looks where she is going, gathers herself, then goes, on a slight arc.
      this.look(x, y, 0.9);
      const back = Math.min(far * 1.1, this.pos.r * 5);
      this.vel.x -= ((x - this.pos.x) / far) * back;
      this.vel.y -= ((y - this.pos.y) / far) * back - this.pos.r * 0.8;
      this.squash.v += 2.2;
      this.gather = this.time + 0.14;
    }
  }

  /** Something worth looking at, in stage pixels: what has just appeared, or a finger. */
  look(x, y, seconds = 1.3) {
    this.interest = { x, y, until: this.time + seconds };
  }

  /** Circles x, y, r in stage pixels that stand for her as she is drawn: head, hips, hands, feet. Returns how many. */
  colliders(out) {
    return this.body.colliders(out);
  }

  /** The live voices: levels 0..1 and the last 32 levels of each, newest last. */
  voice(msg) {
    this.said = msg;
  }

  beat(strength, down) {
    const k = strength * (0.35 + this.groove);
    this.squash.v += k * (down ? 3 : 1.8);
    this.kick(this.rand() * TAU, k * (down ? 0.5 : 0.28));
    this.lit = Math.max(this.lit, k * (down ? 1 : 0.7));
  }

  bud(now) {
    this.born = now;
    this.time = now;
    this.bond = 1;
    // Until it is given a place it keeps beside her, where there is room and no sibling yet.
    const { x, y, r } = this.host.target;
    const n = [...this.painter.crowd].filter((v) => v !== this && v.parent === this.parent && v.leaving == null).length;
    const { w, h } = this.painter;
    const a = Math.atan2(h * 0.4 - y, w * 0.5 + 1 - x) + Math.ceil(n / 2) * (n % 2 ? 0.85 : -0.85);
    this.target = { x: x + Math.cos(a) * r * 1.9, y: y + Math.sin(a) * r * 1.9, r: r * 0.4 };
  }

  leave(now) {
    if (this.leaving != null) return;
    this.leaving = now;
    this.from = { x: this.pos.x, y: this.pos.y, r: this.pos.r };
  }

  /** The nearest ancestor still there. */
  get host() {
    let p = this.parent;
    while (p && !p.alive) p = p.parent;
    return p;
  }

  // ---- what the body does

  /** A push on the skin at an angle: the drop rings with all its modes. */
  kick(angle, k) {
    MODES.forEach((n, i) => {
      const f = (k * MODE_W[i] * 0.42) / (n * n); // soft hands: the fine modes hardly notice
      this.modes[i].a.v += Math.cos(n * angle) * f;
      this.modes[i].b.v += Math.sin(n * angle) * f;
    });
  }

  splash(n, power, angle = -Math.PI / 2, spread = 1.3) {
    for (let i = 0; i < n && this.drops.length < DROPS; i++) {
      const a = angle + (this.rand() - 0.5) * 2 * spread;
      const s = this.pos.r * power * (0.55 + this.rand() * 0.8);
      this.drops.push({ x: this.at.x + Math.cos(a) * this.pos.r * 0.8, y: this.at.y + Math.sin(a) * this.pos.r * 0.8, vx: Math.cos(a) * s, vy: Math.sin(a) * s, r: this.pos.r * (0.05 + this.rand() ** 2 * 0.14), age: this.rand() * -0.06 });
    }
  }

  /** A finger lands on her: she gives way under it, and likes it. */
  touch(x, y) {
    const dx = x - this.pos.x;
    const dy = y - this.pos.y;
    const a = Math.atan2(dy, dx);
    this.kick(a, -1.3);
    this.squash.v += 2.4;
    this.rippleFrom(dx / this.pos.r, dy / this.pos.r, 0.8);
    this.enjoy(1.3);
  }

  enjoy(seconds) {
    this.delight.until = Math.max(this.delight.until, this.time + seconds);
  }

  rippleFrom(x, y, a) {
    this.ripple = { x, y, r: 0, a };
  }

  /** A child has come home: its volume and the shock of it stay in her for a while, as its colour does. */
  absorb(child, angle) {
    this.swell.v += clamp(child.pos.r / this.pos.r, 0.2, 0.8) * 2.6;
    this.squash.v += 2;
    this.lit = 1;
    this.splash(2, 3.6, angle, 0.8);
    this.enjoy(1.6);
  }

  /** At half rate the stage still paints her texture every frame. Fill the intervening picture from the dance keys at the player clock;
   *  only her other springs, expression targets and liquid simulation wait for the full tick. */
  frame(t, dt, sig, between = false) {
    this.time = t;
    const poseDt = dt - this.interim;
    this.interim = between ? dt : 0;
    if (!between) {
      this.mind(t, dt, sig);
      this.hear(dt, sig);
    }
    const dance = this.dance(poseDt, sig);
    this.perform(poseDt, sig);
    this.body.aim(this.under, this.act, this.stepping ? this.dancer.spare(this.grounded(), this.act) : null);
    if (this.stunt && !this.held) performStunt(this.stunt, this.stuntTime, this.body.goal);
    const song = !this.painter.canvas || (this.dances > 0.5 && this.bond <= 0 && this.leaving == null); // in the space of one she has them even while it rests
    this.body.grow(this.limbs, poseDt, this.act?.limbs ?? (song ? WHOLE : null));
    const steps = Math.max(1, Math.ceil(poseDt * 120));
    for (let i = 0; i < steps; i++) this.body.move(poseDt / steps);
    if (!between) {
      const n = Math.max(1, Math.ceil(dt * 120)), h = dt / n;
      for (let i = 0; i < n; i++) this.move(t - dt + h * (i + 1), h, dance);
      this.melt(t, dt);
      this.skin(t);
    }
    this.show(t, poseDt, sig, dance);
    this.painter.request(t);
    return this.alive;
  }

  /** Puts on, takes off, plays with: `+cap:back #222222 "404"`, `-cap`, `~scarf`, `!phone` (wardrobe.js). */
  wear(said, hold) {
    return this.wardrobe.do(said, hold);
  }

  /** What she feels: a mixture like { joy: 0.6, longing: 0.4 } that is there at a moment `at` of her clock and stays for `hold` seconds. */
  feel(mix, { at = this.time + 0.2, hold, pull } = {}) {
    this.feeling.show(mix, { at, hold, pull });
  }

  /** What she feels about what she says: it shows with her first word, or in a moment when she says nothing. `gesture` goes with it. */
  mean(mix, gesture = '') {
    this.meant = mix || GESTURES[gesture] ? { mix, gesture, until: this.time + 12 } : null;
  }

  /** Has it been said? Then her face and body say it, too. */
  utter(t) {
    const m = this.meant;
    if (!m) return;
    const state = this.said?.state;
    if (state === 'listening' || (state === 'thinking' && t < m.until)) return;
    this.meant = null;
    if (m.mix) this.feel(m.mix, { at: t + 0.3, hold: 5 });
    this.gesture(m.gesture);
  }

  /** A small movement of her whole body: a blow to springs that she has anyway. */
  gesture(name) {
    this.strikes = (GESTURES[name] ?? []).map(([wait, what, v]) => ({ at: this.time + wait, what, v }));
  }

  strike(t) {
    for (const s of this.strikes) {
      if (s.done || t < s.at) continue;
      s.done = true;
      if (s.what === 'jump') this.jump(s.v);
      else (s.what === 'yaw' ? this.head.yaw : s.what === 'pitch' ? this.head.pitch : s.what === 'nod' ? this.nod : this.squash).v += s.v;
    }
    if (this.strikes.length && this.strikes.every((s) => s.done)) this.strikes = [];
  }

  /** Moods, attention, blinking: everything that is about being someone. */
  mind(t, dt, sig) {
    const state = this.said?.state;
    let mood = this.mood;
    if (state === 'listening') mood = 'listen';
    else if (state === 'thinking') mood = 'think';
    else if (state === 'speaking' && ['sleepy', 'listen', 'think', 'focus', 'calm'].includes(mood)) mood = 'talk';
    if (this.leaving != null || (this.born != null && t - this.born < 1.2)) mood = 'happy';
    if (mood !== this.felt) {
      const was = this.felt;
      this.felt = mood;
      this.gaze.until = 0; // a new thought, a new look
      if (was) this.react(mood, was);
    }
    this.utter(t);
    if (this.strikes.length) this.strike(t);
    const heard = state === 'listening' || state === 'thinking'; // then she is with him, whatever she felt
    this.feeling.step(t, MOODS[mood] ?? MOODS.calm, heard);

    // attention
    if (this.interest?.until > t) {
      [this.gaze.yaw, this.gaze.pitch] = this.toward(this.interest.x, this.interest.y, 1);
      this.gaze.until = t + 0.25;
    } else if (t > this.gaze.until) this.wander(t, mood);
    const { yaw, pitch } = this.gaze;
    if (Math.abs(yaw - this.eyes.yaw.x) + Math.abs(pitch - this.eyes.pitch.x) > 0.55 && this.blink < 0 && this.rand() < 0.12) this.blink = 0; // big glances come with a blink

    if (t > this.blinkAt) {
      this.blink = 0;
      const often = this.feeling.blinks ?? (mood === 'listen' ? 0.19 : 0.25);
      this.blinkAt = t + (this.rand() < 0.16 ? 0.24 : Math.min(9, (0.45 + this.rand() * 1.1) / Math.max(0.05, often)));
    }
    if (this.blink >= 0) {
      this.blink += dt / (mood === 'sleepy' ? 0.5 : 0.24);
      if (this.blink >= 1) this.blink = -1;
    }
    this.delight.x = approach(this.delight.x, t < this.delight.until ? 1 : 0, 16, dt);
  }

  toward(x, y, k) {
    const dx = x - this.pos.x;
    const dy = y - this.pos.y;
    const l = Math.hypot(dx, dy) + this.pos.r * 0.9 + 1;
    return [(dx / l) * 0.62 * k, (dy / l) * 0.5 * k];
  }

  /** Where the eyes go when nothing calls them. */
  wander(t, mood) {
    const r = this.rand;
    const q = this.char.quick;
    const host = this.host;
    let yaw = (r() - 0.5) * 0.5;
    let pitch = (r() - 0.6) * 0.24;
    let hold = 0.7 + r() * 2.2;
    if (mood === 'listen' || mood === 'talk') { // with him, only rarely away
      const away = r() < (mood === 'talk' ? 0.35 : 0.15);
      yaw *= away ? 0.9 : 0.12;
      pitch = away ? pitch : 0.03;
      hold = away ? 0.4 + r() * 0.4 : 1.4 + r() * 1.8;
    } else if (mood === 'think') {
      yaw = (r() < 0.7 ? 0.36 : -0.34) + (r() - 0.5) * 0.14;
      pitch = -0.3 + (r() - 0.5) * 0.12;
      hold = 0.5 + r() * 1.1;
    } else if (mood === 'focus') {
      yaw *= 0.7;
      pitch = 0.1 + r() * 0.08;
      hold = 0.3 + r() * 0.6;
    } else if (mood === 'sleepy') {
      yaw *= 0.25;
      pitch = 0.05;
      hold = 4;
    } else if (host && r() < 0.35) [yaw, pitch] = this.toward(host.pos.x, host.pos.y, 0.8);
    else if (r() < 0.45) yaw = pitch = 0; // back to him
    this.gaze = { yaw, pitch, until: t + hold / q };
  }

  /** The first gesture of a new mood; the springs do the rest. */
  react(mood, was) {
    if (mood === 'surprise') {
      this.jump(3.4);
      this.squash.v -= 5;
      this.kick(-Math.PI / 2, 0.8);
      this.splash(3, 4.2);
      this.blink = -1;
      return;
    }
    this.blink = 0;
    if (mood === 'happy') this.jump(2.6);
    else if (mood === 'dance') this.jump(2.2);
    else if (mood === 'listen') {
      this.squash.v -= 2.6;
      this.nod.v += 0.6;
    } else if (mood === 'sleepy') this.squash.v += 1.4;
    else if (mood === 'focus') this.squash.v += 1.2;
    else if (was === 'sleepy') this.squash.v -= 3;
  }

  /** Crouch and off she goes; landing is handled where gravity is. */
  jump(v) {
    this.squash.v += 1.5;
    this.hop.v = -v;
  }

  hear(dt, sig) {
    const m = this.said;
    const mic = m ? m.mic : this.parent ? 0 : sig?.mic ?? 0;
    const own = m ? m.voice : this.parent ? 0 : sig?.voice ?? 0;
    const k = 1 - Math.exp(-dt * 38);
    follow(this.mic, m?.micWave, mic, k);
    follow(this.own, m?.voiceWave, own, k);
    const was = this.listen * this.level;
    this.listen = approach(this.listen, m ? (m.state === 'listening' ? 1 : 0) : mic > 0.02 ? 1 : 0, 7, dt);
    this.speak = approach(this.speak, m ? (m.state === 'speaking' ? 1 : 0) : own > 0.02 ? 1 : 0, 9, dt);
    // He pauses: a small nod says she is following.
    this.level = approach(this.level ?? 0, mic, 5, dt);
    if (mic > 0.35) this.spoke = this.time;
    if (was > 0.12 && this.level * this.listen <= 0.12 && this.time - (this.spoke ?? 0) < 1.5) this.nod.v += 1.5;
    // The mouth follows the syllables of what she says; in a song it sings the vowels of the line, or the voice when nobody knows the words.
    const sung = this.parent ? null : sig?.lips;
    const hum = sig && sig.line >= 0 && sig.lineP < 0.92 && !this.parent && this.speak < 0.1 && this.groove > 0.2 ? clamp(sig.mid * 0.75 + sig.onset * 0.35, 0, 0.85) : 0;
    this.mouthing = approach(this.mouthing, Math.max(clamp((own - 0.1) * 1.35, 0, 1) * this.speak, sung?.k ? 0 : hum), 30, dt);
    const { lips } = this.how;
    const says = this.mouthing > 0.03;
    const quick = 1 - Math.exp(-dt * 30);
    const toward = (name, to) => (lips[name] += (to - lips[name]) * quick);
    if (sung?.k && this.speak < 0.1) for (const name in lips) toward(name, sung[name]);
    else {
      const v = this.time * 7;
      toward('k', says ? 1 : 0);
      toward('jaw', this.mouthing * 0.95);
      toward('open', this.mouthing * 0.3);
      toward('width', 0.35 * Math.sin(v) + 0.2 * Math.sin(v * 1.7));
      toward('round', 0.3 + 0.3 * Math.sin(v * 0.8 + 1));
      toward('teeth', 0.4);
    }
  }

  /** Steps that land on the beat. Knowing the phase, she can be in the air before it and down on it. */
  dance(dt, sig) {
    const playing = sig && sig.beat >= 0 && sig.phase !== this.phase;
    this.phase = sig?.phase;
    if (playing) [this.heardBeat, this.heardAt] = [this.time, sig.t];
    const inSong = !this.painter.canvas;
    const free = (1 - this.dances) * (inSong ? 0.32 * (this.held?.k ?? 0) : 1);
    const music = this.time - (this.heardBeat ?? -9) < 0.3;
    const dancing = this.felt === 'dance';
    const want = !music ? (dancing ? 0.5 : 0) : dancing ? 1 : this.felt === 'sleepy' ? 0.1 : 0.3;
    this.groove = approach(this.groove, want, 3.5, dt);
    if (this.groove < 0.01) return null;
    let n = sig?.beat ?? 0;
    let p = sig?.phase ?? 0;
    let energy = sig?.energy ?? 0;
    let bass = sig?.bass ?? 0;
    if (!music) { // no song to be heard: her own quiet one
      const b = this.time * 1.7;
      n = Math.floor(b);
      p = b - n;
      energy = bass = 0.4;
    } else if (sig.hit > 0.9 && this.time - (this.hitAt ?? -9) > 1) {
      this.hitAt = this.time;
      if (dancing && !inSong) {
        if (free > 0.5) this.spin = 1;
        this.splash(5, 5.2);
        this.kick(-Math.PI / 2, 2);
      }
    }
    if (free > 0.5 && dancing && music && n !== this.beatWas && n % 16 === 15) this.spin = 1; // a turn into every fourth bar
    this.beatWas = n;
    const which = Math.floor(n / 8) % 4;
    this.moves = this.moves.map((w, i) => approach(w, i === which ? 1 : 0, 6, dt));
    const [bounce, roll, shimmy, slide] = this.moves;
    const A = this.groove * clamp(0.45 + energy * 0.55 + bass * 0.25, 0.4, 1.25);
    const side = Math.cos(Math.PI * (n + p)); // at one end of the sway on every beat
    const air = 4 * p * (1 - p);
    const p2 = (p * 2) % 1;
    const air2 = 4 * p2 * (1 - p2);
    const a = (n + p) * Math.PI * 0.5;
    return {
      x: free * A * (side * (0.1 * bounce + 0.06 * shimmy + 0.34 * slide) + Math.cos(a) * 0.2 * roll),
      y: -free * A * (air * (0.34 * bounce + 0.13 * slide) + air2 * 0.13 * shimmy + (0.1 + Math.sin(a) * 0.14) * roll),
      roll: free * A * (side * (0.13 * bounce + 0.05 * shimmy - 0.2 * slide) + Math.sin(a) * 0.17 * roll),
      squash: free * A * ((bounce + slide) * (0.2 * Math.exp(-p * 8) - 0.07 * air) + shimmy * (0.13 * Math.exp(-p2 * 6) - 0.04) + roll * 0.05 * Math.cos(TAU * p)),
      shear: free * A * (shimmy * 0.16 * Math.sin(TAU * p) * (n % 2 ? 1 : -1) - side * 0.06 * bounce),
      yaw: free * A * (side * 0.3 * (bounce + slide) + Math.cos(a) * 0.4 * roll),
      light: A * bass * Math.exp(-p * 5) * (inSong ? 0.14 : 0.5),
      size: 1 + A * bass * (inSong ? 0.012 : 0.05) * Math.exp(-p * 6),
      joy: dancing ? A * smooth(0.55, 0.95, air) * (n % 4 === 3 || slide > 0.5 ? 1 : 0) : 0,
    };
  }

  /** Her choreography, if there is a song to dance to: written into `under`. While somebody speaks she keeps still, nearly. */
  perform(dt, sig) {
    const { under, dancer, body } = this;
    const on = dancer?.score && this.time - (this.heardBeat ?? -9) < 0.3;
    const calm = this.said && this.said.state !== 'idle' ? 0.35 : this.felt === 'sleepy' ? 0.4 : 1;
    this.dances = approach(this.dances, on ? calm : 0, on ? 6 : 2.5, dt);
    this.stepping = this.dances > 0.01 && !!dancer?.at(sig?.t ?? this.heardAt ?? 0, under, this.dances); // when the music is gone it fades where it was
    if (this.stepping) return;
    under.set(REST);
    if (this.dances < 0.01) body.angle *= Math.exp(-dt * 4);
  }

  /** How far a stunt leaves the small movements of the dance to her, 0..1: in the air there is no wave. */
  grounded() {
    const cue = this.held ? null : this.stunt;
    if (!cue) return 1;
    const u = (this.stuntTime - cue.from) / (cue.till - cue.from);
    return 1 - smooth(0, 0.15, u) * (1 - smooth(0.85, 1, u));
  }

  /** One move of the repertoire from the next one on, by its name; null: the choreography goes on. */
  set dancing(name) {
    this.dancer?.ask(name, this.heardAt ?? 0);
  }

  move(t, h, dance) {
    const { pos, vel, target } = this;
    const r = Math.max(pos.r, 1);
    const P = this.host;
    let ax = 0;
    let ay = 0;
    if (P && this.leaving != null) [ax, ay] = this.goHome(t, h, P);
    else if (P && this.born != null && t - this.born < 0.3) this.grow(t, P);
    else {
      const w = t < (this.gather ?? 0) ? 3 : 8.4;
      const z = 0.74;
      ax = w * w * (target.x - pos.x) - 2 * z * w * vel.x;
      ay = w * w * (target.y - pos.y) - 2 * z * w * vel.y;
      vel.x += ax * h;
      vel.y += ay * h;
      pos.x += vel.x * h;
      pos.y += vel.y * h;
      vel.r += (90 * (target.r - pos.r) - 13 * vel.r) * h;
      pos.r = Math.max(0.01, pos.r + vel.r * h);
      if (P && this.bond > 0) this.part(t, P);
    }
    // the hop: thrown up, pulled down, soft landing
    const hop = this.hop;
    if (hop.v || hop.y) {
      hop.v += 17 * h;
      hop.y += hop.v * h;
      if (hop.y >= 0) {
        const hit = hop.v;
        hop.y = 0;
        hop.v = hit > 1.2 ? -hit * 0.28 : 0;
        this.squash.v += hit * 1.7;
        this.kick(Math.PI / 2, -hit * 0.2);
      }
    }
    // everything loose in her lags behind what the body does
    const gx = clamp(ax / r, -90, 90);
    const gy = clamp(ay / r, -90, 90);
    this.squash.v += gy * 0.05 * h * 8;
    this.shear.v -= gx * 0.06 * h * 8;
    spring(this.squash, dance?.squash ?? 0, 19, 0.24, h);
    spring(this.shear, dance?.shear ?? 0, 16, 0.24, h);
    spring(this.slosh.x, clamp(-vel.x / r / 9, -0.4, 0.4) + (dance?.x ?? 0) * 0.8, 8, 0.28, h);
    spring(this.slosh.y, clamp(-vel.y / r / 9, -0.4, 0.4) - hop.y * 0.2, 8, 0.28, h);
    spring(this.swell, 0, 11, 0.3, h);
    spring(this.nod, 0, 15, 0.45, h);
    for (let i = 0; i < MODES.length; i++) {
      const m = this.modes[i];
      const w = MODE_W[i];
      const z = MODE_D[i] / w;
      spring(m.a, 0, w, z, h);
      spring(m.b, 0, w, z, h);
    }
    spring(this.eyes.yaw, this.gaze.yaw + this.pose[KEY.lookX] * 0.42, 34, 0.85, h);
    spring(this.eyes.pitch, this.gaze.pitch + this.pose[KEY.lookY] * 0.34, 34, 0.85, h);
    spring(this.head.yaw, this.gaze.yaw * 0.62 + this.pose[KEY.lookX] * 0.34, 10, 0.75, h);
    spring(this.head.pitch, this.gaze.pitch * 0.62 + this.pose[KEY.lookY] * 0.22, 10, 0.75, h);
    spring(this.nest.x, this.nestAt[0], 9, 0.7, h);
    spring(this.nest.y, this.nestAt[1], 9, 0.7, h);
    spring(this.nest.k, this.nestAt[2], 9, 0.7, h);
    const { w: quick, goal } = this.feeling;
    for (let i = 0; i < KEYS.length; i++) {
      const [follows, z] = RATES[i];
      const w = Math.min(48, quick * follows);
      this.poseV[i] += (w * w * (goal[i] - this.pose[i]) - 2 * z * w * this.poseV[i]) * h;
      this.pose[i] += this.poseV[i] * h;
    }
    for (let i = this.drops.length - 1; i >= 0; i--) {
      const d = this.drops[i];
      d.age += h;
      const dx = this.at.x - d.x;
      const dy = this.at.y - d.y;
      const l = Math.hypot(dx, dy) || 1;
      const pull = smooth(0.05, 0.4, d.age) * r * 60;
      d.vx += ((dx / l) * pull - d.vx * 1.6) * h;
      d.vy += ((dy / l) * pull + r * 5 - d.vy * 1.6) * h;
      d.x += d.vx * h;
      d.y += d.vy * h;
      if (d.age > 0.2 && l < r * 0.72) {
        this.kick(Math.atan2(-dy, -dx), 0.5);
        this.drops.splice(i, 1);
      }
    }
  }

  /** Before a child is born she swells towards where it will go, and it grows in the bulge. */
  grow(t, P) {
    const p = clamp((t - this.born) / 0.3, 0, 1);
    const a = Math.atan2(this.target.y - P.pos.y, this.target.x - P.pos.x);
    const r = Math.min(this.target.r, P.pos.r * 0.6);
    const d = P.pos.r * lerp(0.45, 1.02, p * p);
    this.pos.x = P.pos.x + Math.cos(a) * d;
    this.pos.y = P.pos.y + Math.sin(a) * d;
    this.pos.r = r * lerp(0.35, 0.8, p);
    const v = P.pos.r * 7.5;
    this.vel = { x: Math.cos(a) * v, y: Math.sin(a) * v, r: r * 1.5 };
    this.bond = 1;
    P.look(this.target.x, this.target.y, 1.1);
  }

  /** The thread between them thins with the distance and snaps; both recoil. */
  part(t, P) {
    const dx = this.pos.x - P.pos.x;
    const dy = this.pos.y - P.pos.y;
    const gap = Math.hypot(dx, dy) - P.pos.r - this.pos.r;
    const reach = P.pos.r * 0.5 + this.pos.r * 0.9;
    this.bond = Math.min(this.bond, 1 - clamp(gap / reach, 0, 1), 1 - clamp((t - this.born - 0.65) / 0.3, 0, 1));
    if (this.bond < 0.3) this.bond -= 0.05; // once torn, the ends draw back at once
    if (this.bond > 0) return;
    this.bond = 0;
    this.born = null;
    const a = Math.atan2(dy, dx);
    P.kick(a, 1);
    this.kick(a + Math.PI, 0.9);
    P.swell.v -= 0.5;
  }

  /** Leaves what it is doing, leaps, touches her skin, sinks in. */
  goHome(t, h, P) {
    const age = t - this.leaving;
    const { from, pos } = this;
    const dx = P.pos.x - from.x;
    const dy = P.pos.y - from.y;
    const l = Math.hypot(dx, dy) || 1;
    const p = clamp((age - 0.16) / 0.66, 0, 1);
    const e = p * p * (p * 0.7 + 0.3) - Math.sin(clamp(age / 0.24, 0, 1) * Math.PI) * 0.2 * Math.min(1, from.r / l);
    const lift = Math.sin(p * Math.PI) * Math.min(l * 0.12, from.r);
    const x = from.x + dx * e + (dy / l) * lift * Math.sign(dx || 1);
    const y = from.y + dy * e - (dx / l) * lift * Math.sign(dx || 1);
    const vx = (x - pos.x) / h;
    const vy = (y - pos.y) / h;
    const a = [(vx - this.vel.x) / h, (vy - this.vel.y) / h];
    this.vel.x = vx;
    this.vel.y = vy;
    pos.x = x;
    pos.y = y;
    pos.r = Math.min(from.r * lerp(1, 0.8, p), P.pos.r * lerp(2, 0.8, p));
    const gap = Math.hypot(P.pos.x - x, P.pos.y - y) - P.pos.r - pos.r;
    this.bond = 1 - clamp(gap / (P.pos.r * 0.35 + pos.r * 0.5), 0, 1);
    const angle = Math.atan2(y - P.pos.y, x - P.pos.x);
    if (this.bond > 0) P.look(x, y, 0.3);
    if (gap < 0 && this.touching == null) {
      this.touching = angle;
      P.kick(angle, 1.7);
      P.rippleFrom(Math.cos(angle), Math.sin(angle), 1);
    }
    if (this.touching != null) { // its colour runs into her from the place where they met
      const k = smooth(0, 1, -gap / (pos.r * 2));
      P.ink = { x: (x - P.pos.x) / P.pos.r, y: (y - P.pos.y) / P.pos.r, r: (pos.r / P.pos.r) * lerp(0.9, 1.3, k), a: 0.9 * k, color: this.color[1].slice() };
    }
    if (p >= 1) {
      this.alive = false;
      this.bond = 0;
      P.absorb(this, this.touching ?? angle);
    }
    return a;
  }

  // ---- forms

  setProps(nodes) {
    const past = this.worn;
    this.worn = [];
    const change = (this.change = {}); // a later change makes an unfinished earlier one void
    const wait = this.solid ? 150 : 0; // a drawing inside her goes under before her outline moves
    this.solid = false; // she is liquid while she changes, and clears only over a finished drawing
    const node = nodes.find((n) => n.childNodes.length);
    if (!node) {
      this.shed([...this.old, ...past], 0); // also what an unfinished change was about to put away
      if (this.shell) this.flow([[0, this.shell], [260, null]], change);
      this.shell = this.cover = null;
      this.nestAt = [0, 0, 1];
      return;
    }
    const front = sheet(node, this.painter.canvas.nextSibling);
    this.worn = [front];
    this.old.push(...past);
    this.fit();
    Promise.all([coverOf(node, this.painter.root.parentNode), ready()]).then(([cover]) => {
      if (this.change !== change || !this.alive) return;
      const becomes = this.covers(cover);
      const both = formOf(cover.map((a, i) => Math.max(a, clamp(ROUND[i * 2] / CELL + 0.5, 0, 1))));
      const drawing = becomes ? formOf(cover) : null;
      if (becomes) {
        this.painter.canvas.before(front);
        this.settleFace(drawing.f);
      } else {
        const back = aura(node, this.painter);
        if (back) this.worn.push(back);
        this.nestAt = [0, 0, 1];
      }
      this.fit();
      if (becomes) setTimeout(() => this.change === change && (this.solid = true), 560);
      // The liquid takes the new outline first, the drawing surfaces in it, then the liquid is itself again.
      this.flow(becomes ? [[wait, drawing]] : [[wait, both], [wait + 330, null]], change);
      this.shell = becomes ? drawing : both;
      // The same thing again, only richer, comes up over the old one; anything else takes its place.
      const same = this.cover && alike(this.cover, cover) > 0.6;
      this.cover = cover;
      this.appear(wait + (becomes ? 380 : 110), same, wait > 0);
    }, () => this.change === change && this.appear(0, false, false));
  }

  appear(delay, same, inside) {
    this.shed(this.old, same ? delay + 300 : inside ? 40 : 0, inside ? 110 : 300);
    for (const s of this.worn) s.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 420, delay, easing: 'ease-out', fill: 'forwards' });
  }

  shed(sheets, delay, duration = 300) {
    for (const s of sheets) {
      s.animate([{ opacity: 0 }], { duration, delay, easing: 'ease-in-out', fill: 'forwards' }).finished.then(() => {
        s.remove();
        this.old = this.old.filter((o) => o !== s);
      }, () => {});
    }
    this.old = [...new Set([...this.old, ...sheets])];
  }

  /** Does the drawing take the place of her body, or does she wear it? */
  covers(cover) {
    if (FACE.every(([x, y]) => cover[cell(x, y)] > 0.8)) return true;
    let mine = 0;
    let all = 0;
    for (let i = 0; i < cover.length; i++) {
      if (ROUND[i * 2] <= 0) continue;
      all++;
      if (cover[i] > 0.8) mine++;
    }
    return mine / all > 0.55;
  }

  /** The face goes where the form has most room for it. */
  settleFace(f) {
    let best = -1e9;
    for (let i = 0; i < GRID * GRID; i++) {
      const x = cellAt(i % GRID);
      const y = cellAt(Math.floor(i / GRID));
      const v = Math.min(f[i * 2], 42) - Math.hypot(x, y + 4) * 0.16;
      if (v <= best) continue;
      best = v;
      this.nestAt = [x, y + 4, clamp(f[i * 2] / 42, 0.3, 1)];
    }
  }

  flow(steps, change) {
    for (const [ms, form] of steps) {
      setTimeout(() => {
        if (this.change === change) this.goalForm = form;
      }, ms);
    }
    this.form ??= ROUND.slice();
    this.formV ??= new Float32Array(this.form.length);
  }

  /** The outline flows towards the wanted form, a little beyond it, and back. */
  melt(t, dt) {
    this.glass = approach(this.glass, this.solid ? 1 : 0, this.solid ? 5 : 16, dt);
    if (!this.form || this.resting) {
      if (this.resting && this.goalForm !== this.resting) this.resting = null;
      else return;
    }
    const goal = this.goalForm;
    if (goal) relax(goal, 5);
    const h = Math.min(dt, 0.033);
    const still = flow(this.form, this.formV, goal ? goal.f : ROUND, 190 * h, Math.exp(-15 * h), h);
    this.formChanged = true;
    if (still > 0.12 || goal?.sweeps > 0) return;
    if (goal) this.resting = goal;
    else {
      this.form = this.formV = null;
      this.formChanged = false;
    }
  }

  // ---- the picture

  /** The outline: her own vibrations, a slow restlessness, and the voices. */
  skin(t) {
    const out = this.painter.rings;
    const o = this.slot * RING;
    const p = this.pose;
    const c = this.char;
    const loose = (0.006 + this.shape * 0.03) * p[KEY.wob] * lerp(1, 0.4, this.glass);
    const still = 1 - this.glass; // a form she has taken keeps its own proportions
    const amp = MODES.map((n, i) => {
      const m = this.modes[i];
      const s = t * (0.35 + n * 0.13) + i * 9.1 + this.slot * 3;
      return [m.a.x + (loose / (n - 1)) * Math.sin(s * 1.7 + Math.sin(s)), m.b.x + (loose / (n - 1)) * Math.cos(s * 1.3 + Math.sin(s * 0.7))];
    });
    amp[0][0] += (p[KEY.wide] + c.wide) * still;
    amp[1][1] += (p[KEY.drop] + c.drop) * still;
    amp[2][0] += c.square * still;
    for (const a of amp) for (let j = 0; j < 2; j++) a[j] = 0.17 * Math.tanh(a[j] / 0.17); // tension holds her together
    for (let j = 0; j < RING; j++) {
      let r = 0;
      for (let i = 0; i < MODES.length; i++) r += amp[i][0] * COS[i][j] + amp[i][1] * SIN[i][j];
      out[o + j] = r;
    }
    if (this.listen > 0.01) {
      for (let j = 0; j < RING; j++) {
        const u = HEAR[j];
        out[o + j] -= this.listen * at(this.mic, 1 - u) * (0.035 + 0.035 * Math.sin(u * 26 - t * 15)) * (1 - u * 0.4);
      }
    }
    if (this.speak > 0.01) {
      for (let j = 0; j < RING; j++) {
        const u = SPEAK[j];
        out[o + j] += this.speak * at(this.own, 1 - u * 0.4) * (0.08 + 0.035 * Math.cos(u * 1.6 - t * 9));
      }
    }
    if (!this.parent) {
      for (let j = 0; j < RING; j++) {
        out[SLOTS * RING + j] = at(this.mic, j / (RING - 1));
        out[(SLOTS + 1) * RING + j] = at(this.own, j / (RING - 1));
      }
    }
  }

  show(t, dt, sig, dance) {
    const p = this.pose;
    const g = (i) => p[i];
    const { pos, vel, char, data: u } = this;
    for (let i = 0; i < 3; i++) for (let j = 0; j < 3; j++) this.color[i][j] = approach(this.color[i][j], this.targetColor[i][j], 3.2, dt);

    // ---- the body as a matrix: tilt, lag, stretch along the way, squash
    const breathe = Math.sin((this.air = (this.air ?? this.slot) + dt * g(KEY.pace)));
    const expression = this.painter.canvas ? 1 : this.held?.k ?? 0;
    const speed = Math.hypot(vel.x, vel.y);
    const e = 0.36 * Math.tanh(speed / (Math.max(pos.r, 12) * 16));
    const dx = speed > 1 ? vel.x / speed : 1;
    const dy = speed > 1 ? vel.y / speed : 0;
    const v00 = 1 + e * dx * dx - e * 0.55 * dy * dy;
    const v11 = 1 + e * dy * dy - e * 0.55 * dx * dx;
    const v01 = e * 1.55 * dx * dy;
    const flat = 0.34 * Math.tanh((this.squash.x - breathe * g(KEY.breath)) / 0.34);
    const qx = 1 + flat * 0.62;
    const qy = 1 - flat;
    const lag = 0.3 * Math.tanh(this.shear.x / 0.3);
    const { body } = this;
    const lean = g(KEY.roll) + char.tilt + (dance?.roll ?? 0) + Math.sin(t * 0.8 + this.slot) * 0.025 + clamp(vel.x / (pos.r * 40 + 1), -0.25, 0.25);
    // shear × stretch × squash, then turned and scaled
    const a = (v00 + lag * v01) * qx;
    const b = v01 * qx;
    const c = (v01 + lag * v11) * qy;
    const d = v11 * qy;
    // On the song floor the lens alone sets the scale. Keep the bends, without inflating the whole silhouette.
    const size = (pos.r / SKIN) * lerp(1 / Math.sqrt(a * d - b * c),
      (g(KEY.size_) + this.swell.x + breathe * g(KEY.breath) * 0.6) * (dance?.size ?? 1), expression);
    const turned = (out, angle, k) => {
      const cs = Math.cos(angle) * k;
      const sn = Math.sin(angle) * k;
      out[0] = cs * a - sn * b;
      out[1] = sn * a + cs * b;
      out[2] = cs * c - sn * d;
      out[3] = sn * c + cs * d;
      return out;
    };
    // how much shorter her local lengths can be than on screen; the glow is round in screen space
    const tr = a * a + b * b + c * c + d * d;
    const det2 = (a * d - b * c) ** 2;
    const halo = Math.sqrt(Math.max(0.09, (tr - Math.sqrt(Math.max(0, tr * tr - 4 * det2))) / 2));
    const x = pos.x + ((dance?.x ?? 0) + expression * g(KEY.shake) * 0.022 * Math.sin(t * 74)) * pos.r;
    const bounce = this.hop.y + (dance?.y ?? 0);
    const y = pos.y + (bounce + flat * 0.55 + this.nod.x * 0.12) * pos.r;
    body.solve(expression);
    const frame = turned(this.frameM, lean, size);
    const steps = this.dances > 0.5 ? this.dancer : null;
    body.project(frame, x, y, this.act, dt, this.color, steps?.hands, steps?.fingers, this.rim, steps?.learnedAt);
    body.matrices(frame, this.roundM, this.headM);
    const { head } = body.at;
    const own = head.r / SKIN;
    const m = this.roundM;
    const det = m[0] * m[3] - m[1] * m[2] || 1;
    this.at.x = head.x;
    this.at.y = head.y;
    const { box } = this;
    // Her light reaches farther where she is stretched, and only there.
    const reach = SKIN * own * 1.16 * (1 + e) * (1 + Math.abs(flat) * 0.6);
    const across = body.wide * Math.max(1, body.shape[4], body.shape[5], body.shape[6], body.shape[7]), up = Math.max(1, body.high);
    const [ca, sa] = [Math.abs(Math.cos(body.angle + lean)), Math.abs(Math.sin(body.angle + lean))];
    const form = this.form ? SKIN * own * 2.8 * (1 + e) * (1 + flat * 0.6) : 0;
    for (let i = 0; i < 4; i++) {
      const o = i < 2 ? -1 : 1;
      const at = i % 2 ? head.y : head.x;
      const light = reach * Math.max(1, i % 2 ? Math.hypot(ca * up, sa * across) : Math.hypot(ca * across, sa * up));
      box[i] = body.box[i] + o * light;
      if (form) box[i] = o * Math.max(o * box[i], o * at + form);
      for (const q of this.drops) box[i] = o * Math.max(o * box[i], o * (i % 2 ? q.y : q.x) + q.r + reach);
    }

    // ---- light
    this.lit *= Math.exp(-dt * 5);
    this.turn += dt * g(KEY.swirl);
    const talk = this.speak * this.own[WAVE - 1];
    const light = g(KEY.light) + breathe * 0.05 + this.lit * 0.35 + (dance?.light ?? 0) + talk * 0.35 + this.listen * at(this.mic, 0.4) * 0.5 + this.delight.x * 0.2;
    this.think = approach(this.think ?? 0, this.felt === 'think' ? 1 : 0, 4, dt);
    const { ink, ripple } = this;
    ink.a *= Math.exp(-dt * 2.4);
    ink.r += dt * 0.9;
    ink.x *= Math.exp(-dt * 1.2);
    ink.y *= Math.exp(-dt * 1.2);
    ripple.r += dt * 2.6;
    ripple.a *= Math.exp(-dt * 2.6);

    const near = body.near;
    u.set([x + (frame[0] * body.x + frame[2] * body.y) * near, y + (frame[1] * body.x + frame[3] * body.y) * near, own, this.slot], 0);
    u.set([m[3] / det, -m[1] / det, -m[2] / det, m[0] / det], 4);
    u.set([this.form ? 1 : 0, this.glass, light, (g(KEY.glow) + this.lit * 0.5 + (dance?.light ?? 0)) * (this.painter.canvas ? 1 : 0.3)], 8);
    u.set([...this.color[0], this.turn], 12);
    u.set([...this.color[1], this.think], 16);
    u.set([...this.color[2], this.parent ? 0 : this.listen], 20);
    u.set([this.slosh.x.x, this.slosh.y.x, this.parent || !this.painter.canvas ? 0 : this.speak, halo], 24); // in the space of a song nothing is drawn round her
    u.set([ink.x, ink.y, ink.r, ink.a], 28);
    u.set([...ink.color, this.bond], 32);
    u.set([ripple.x, ripple.y, ripple.r, ripple.a], 36);
    u[40] = own;
    u[41] = body.shape[8];
    u[42] = body.shape[9];
    for (let i = 0; i < 8; i++) u[44 + i] = body.shape[i];
    const fx = body.seen[AT.face], fy = body.seen[AT.face + 1], fz = body.seen[AT.face + 2];
    this.facing.yaw = (dance?.yaw ?? 0) + Math.atan2(fx, fz);
    this.facing.pitch = Math.atan2(fy, Math.hypot(fx, fz));
    this.headR = own; // pixels per unit of her head
    this.express(t, dt, g, dance);
    this.flesh.set(this.box);
    this.wardrobe.step(t, dt, sig);
    this.wardrobe.build(t); // may reach further than she does
    this.sole = Math.max(body.box[3], this.wardrobe.sole) + 1.5 * own;
    this.airborne = Math.max(0, body.pose[AT.lift] * 0.85 * own - bounce * pos.r);
    if (this.wardrobe.count[0]) u[11] *= 0.3; // her light would lie like a veil over what is behind her

    if (this.worn.length || this.old.length) this.carry(this.headM);
  }

  /** The face: every feature sits on a ball that turns, the eyes a little ahead of it. */
  express(t, dt, g, dance) {
    const { char, spot } = this;
    this.spin = Math.max(0, this.spin - dt / 0.62);
    const s = 1 - this.spin;
    const whirl = this.spin ? TAU * s * s * (3 - 2 * s) : 0;
    const yaw = this.head.yaw.x + this.facing.yaw + whirl;
    const pitch = this.head.pitch.x + this.facing.pitch + g(KEY.pitch) + this.nod.x * 0.35;
    const small = 1 + 0.34 * (1 - smooth(20, 62, this.pos.r)); // like small type, a small face is drawn larger
    const k = small * this.nest.k.x;
    const ox = this.nest.x.x;
    const oy = this.nest.y.x + (1 - small) * 4;
    const [ey, ep] = [yaw + (this.eyes.yaw.x - this.head.yaw.x) * 0.8, pitch + (this.eyes.pitch.x - this.head.pitch.x) * 0.8];
    const on = (x, y, eyes) => {
      const [yw, pt] = eyes ? [ey, ep] : [yaw, pitch];
      const X = x / SKIN;
      const Y = y / SKIN;
      const Z = Math.sqrt(1 - X * X - Y * Y);
      const x1 = X * Math.cos(yw) + Z * Math.sin(yw);
      const z1 = Z * Math.cos(yw) - X * Math.sin(yw);
      const y1 = Y * Math.cos(pt) + z1 * Math.sin(pt);
      const z2 = z1 * Math.cos(pt) - Y * Math.sin(pt);
      spot[0] = ox + x1 * SKIN * k;
      spot[1] = oy + y1 * SKIN * k;
      spot[2] = clamp(z2 / Z, 0.2, 1.12);
      spot[3] = smooth(0, 0.3, z2);
    };
    // Inside the parent there is only liquid: a child's face is there as far as the child is out of her.
    const P = this.bond > 0 ? this.host : null;
    const { how } = this;
    how.cheek = char.cheek;
    how.out = P ? smooth(0.3, 1.05, (Math.hypot(this.pos.x - P.pos.x, this.pos.y - P.pos.y) - P.pos.r) / this.pos.r) : 1;
    how.joy = Math.max(this.delight.x, dance?.joy ?? 0);
    how.lid = this.blink < 0 ? 0 : this.blink < 0.3 ? smooth(0, 0.3, this.blink) : 1 - smooth(0.42, 1, this.blink);
    how.k = k;
    how.small = small;
    how.apart = 17.5 * char.apart;
    how.yaw = this.eyes.yaw.x;
    how.pitch = this.eyes.pitch.x;
    lay(this.face, g, on, spot, how);
  }

  /** What she wears is drawn at the size she is going to have, and scaled only on the way there. */
  fit() {
    this.sheetR = this.target.r;
    const side = (this.sheetR * 200) / SKIN;
    for (const s of [...this.worn, ...this.old]) s.style.width = s.style.height = `${side.toFixed(1)}px`;
  }

  carry(m) {
    if (Math.abs(this.sheetR - this.target.r) > 1 && Math.abs(this.pos.r - this.target.r) < this.target.r * 0.03) this.fit();
    const k = SKIN / this.sheetR;
    const half = (this.sheetR * 100) / SKIN;
    const css = `matrix(${(m[0] * k).toFixed(4)},${(m[1] * k).toFixed(4)},${(m[2] * k).toFixed(4)},${(m[3] * k).toFixed(4)},${(this.at.x - half).toFixed(2)},${(this.at.y - half).toFixed(2)})`;
    for (const s of [...this.worn, ...this.old]) s.style.transform = css;
  }

  dispose() {
    this.alive = false;
    for (const s of [...this.worn, ...this.old]) s.remove();
    this.painter.leave(this);
  }
}

/** The same hue with at least this much light in it. */
function glowing(c, least) {
  const light = (x) => 0.3 * x[0] + 0.59 * x[1] + 0.11 * x[2];
  if (light(c) >= least) return c;
  const k = Math.min(1 / Math.max(...c, 0.01), least / Math.max(light(c), 0.01));
  const full = c.map((v) => v * k);
  const white = clamp((least - light(full)) / (1 - light(full)), 0, 1);
  return full.map((v) => lerp(v, 1, white));
}

function hex(c) {
  const v = parseInt(/^#?([0-9a-f]{6})$/i.exec(String(c).trim())?.[1] ?? 'ffffff', 16);
  return [(v >> 16) / 255, ((v >> 8) & 255) / 255, (v & 255) / 255];
}

/** Seconds from now, the spring, and how hard. */
const GESTURES = {
  nod: [[0.05, 'nod', 3.2], [0.42, 'nod', 2.4]],
  shake: [[0, 'yaw', -7], [0.2, 'yaw', 12], [0.44, 'yaw', -12], [0.68, 'yaw', 7]],
  hop: [[0.05, 'jump', 2.8]],
  bow: [[0, 'pitch', 9], [0, 'squash', 1.6], [0.45, 'pitch', 3]],
  shrug: [[0, 'squash', -3.4], [0.1, 'pitch', -3], [0.5, 'squash', 3]],
  start: [[0, 'jump', 1.6], [0, 'squash', -5]],
  sink: [[0, 'squash', 3], [0.15, 'pitch', 6], [0.5, 'squash', 2]],
};
export const VELODY_GESTURES = Object.keys(GESTURES);
export const VELODY_MOODS = Object.keys(MOODS);
