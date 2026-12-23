// Her face as a rig of muscles. Nothing here is a finished expression: an emotion is a direction in the space of the muscles,
// a face is a mixture of emotions and single muscles, and every muscle is pulled there by a spring of its own (velody.js).
// L and R are left and right on the screen.
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const lerp = (a, b, t) => a + (b - a) * t;

/** Every muscle: [at rest, the part of the face it belongs to, how several emotions share it]. `most`: they add up. */
export const MUSCLES = {
  inL: [0, 'brow'], inR: [0, 'brow'], outL: [0, 'brow'], outR: [0, 'brow'], // ends of the brows, -1 down .. 1 up
  knit: [0, 'brow'], // brows drawn together
  lidUL: [0, 'eye'], lidUR: [0, 'eye'], // upper lids: -0.4 torn open .. 1 shut
  lidDL: [0, 'eye'], lidDR: [0, 'eye'], // lower lids: the smile of the eyes, 1 shut from below
  squeezeL: [0, 'eye'], squeezeR: [0, 'eye'], // shut with force
  size: [1, 'eye'], pupil: [1, 'eye'], glint: [1, 'eye'], heart: [0, 'eye'], star: [0, 'eye'],
  lookX: [0, 'eye'], lookY: [0, 'eye'], // where the emotion looks, -1..1; added to what calls the eyes
  wet: [0, 'eye', 'most'], tear: [0, 'eye', 'most'],
  blush: [0.55, 'cheek', 'most'], hatch: [0, 'cheek', 'most'], flush: [0, 'cheek', 'most'], // flush: 1 red with it, -1 pale
  cornerL: [0.42, 'mouth'], cornerR: [0.42, 'mouth'], // -1 down .. 1 up
  width: [0, 'mouth'], open: [0, 'mouth'], jaw: [0, 'mouth'], round: [0, 'mouth'], press: [0, 'mouth'],
  teeth: [0, 'mouth'], grit: [0, 'mouth'], bite: [0, 'mouth'], tongue: [0, 'mouth'], wave: [0, 'mouth'], // wave: a trembling lip
};
/** What the body adds to a feeling. */
export const BODY = {
  pitch: [0, 'body'], roll: [0, 'body'], light: [0.75, 'body'], glow: [0.8, 'body'], swirl: [0.35, 'body'], wob: [0.5, 'body'], breath: [0.016, 'body'],
  pace: [1.7, 'body'], wide: [0, 'body'], drop: [0.012, 'body'], size_: [1, 'body'], shake: [0, 'body', 'most'],
};
export const RIG = { ...MUSCLES, ...BODY };
export const KEYS = Object.keys(RIG);
export const KEY = Object.fromEntries(KEYS.map((k, i) => [k, i]));
export const REST = Float64Array.from(KEYS, (k) => RIG[k][0]);
const PARTS = ['brow', 'eye', 'cheek', 'mouth', 'body'];
const PART = Uint8Array.from(KEYS, (k) => PARTS.indexOf(RIG[k][1]));
const MOST = Uint8Array.from(KEYS, (k) => +(RIG[k][2] === 'most'));

/** `in: .5` is both sides, `inL: .5` one. */
const PAIRS = ['in', 'out', 'lidU', 'lidD', 'squeeze', 'corner'];
export function sided(own) {
  const out = {};
  for (const [k, v] of Object.entries(own)) if (PAIRS.includes(k)) [out[`${k}L`], out[`${k}R`]] = [out[`${k}L`] ?? v, out[`${k}R`] ?? v];
  for (const [k, v] of Object.entries(own)) if (k in RIG) out[k] = v;
  return out;
}
const vector = (own) => {
  const all = sided(own);
  return Float64Array.from(KEYS, (k, i) => all[k] ?? (MOST[i] && RIG[k][1] !== 'cheek' ? 0 : RIG[k][0]));
};

// Where an emotion lives: sadness is read in the brows and the eyes, joy in the mouth. `at` is how strongly it holds [brow, eye,
// cheek, mouth, body] against the others, so that a smile through tears keeps the smile and the tears.
// `on`: seconds to its peak; `off`: to let go; `blinks` per second.
export const EMOTIONS = {
  joy: { at: [0.6, 0.7, 1, 2, 1], on: 0.16, off: 0.5, in: 0.5, out: 0.35, lidD: 0.36, size: 1.12, glint: 1.25, blush: 1, corner: 1, width: 0.7, jaw: 0.62, teeth: 1, light: 0.95, glow: 1, wob: 0.75, pace: 2.3, pitch: -0.05 },
  mirth: { at: [0.7, 1.5, 1, 2.2, 1.4], on: 0.12, off: 0.45, in: 0.35, out: 0.55, lidD: 1, squeeze: 1, blush: 1.2, corner: 1, width: 1, jaw: 1, teeth: 1, light: 1, pitch: -0.15, shake: 0.3, wob: 1, pace: 3.2, breath: 0.03 },
  tender: { at: [0.9, 1.1, 1, 1, 0.9], on: 0.4, off: 0.8, in: 0.4, out: -0.12, lidU: 0.36, lidD: 0.24, blush: 0.95, corner: 0.72, width: 0.05, roll: 0.12, light: 0.85, pace: 1.4, blinks: 0.2 },
  love: { at: [0.7, 1.9, 1.4, 1, 1], on: 0.22, off: 0.7, in: 0.55, out: 0.25, size: 1.2, heart: 1, blush: 1.5, corner: 0.95, width: 0.25, jaw: 0.3, teeth: 0.5, roll: -0.1, light: 1, glow: 1.15, breath: 0.03, blinks: 0.12 },
  shy: { at: [0.9, 1.1, 1.6, 1.3, 1], on: 0.3, off: 0.7, in: 0.6, out: -0.25, lidU: 0.28, lookX: -0.75, lookY: 0.6, blush: 1.6, hatch: 1, corner: 0.35, width: -0.6, wave: 0.4, press: 0.3, roll: 0.17, pitch: 0.09, wide: -0.02, blinks: 0.9 },
  longing: { at: [1.5, 1.6, 0.7, 0.8, 1], on: 0.5, off: 1, in: 0.85, out: -0.4, lidU: 0.12, size: 1.1, wet: 0.3, glint: 1.4, lookX: 0.45, lookY: -0.75, blush: 0.5, corner: 0, width: -0.35, open: 0.3, jaw: 0.12, roll: -0.14, pitch: -0.1, light: 0.65, pace: 1.2, blinks: 0.15 },
  sad: { at: [2, 1.5, 0.5, 0.8, 1], on: 0.65, off: 1.3, in: 1, out: -0.7, lidU: 0.36, lookY: 0.6, wet: 0.4, blush: 0.2, corner: -0.85, width: -0.1, press: 0.25, light: 0.5, glow: 0.5, pitch: 0.13, wide: 0.04, drop: 0.045, wob: 0.25, pace: 1.1, breath: 0.03, blinks: 0.35 },
  grief: { at: [1.8, 2, 1, 1.35, 1.3], on: 0.35, off: 1.2, in: 1, out: -0.8, knit: 0.5, lidU: 0.5, lidD: 0.5, wet: 1, tear: 1, blush: 0.9, corner: -1, width: 0.5, open: 0.5, jaw: 0.8, wave: 0.6, light: 0.55, pitch: -0.03, shake: 0.4, drop: 0.04, breath: 0.05, pace: 3 },
  pain: { at: [1.6, 1.7, 1, 1.5, 1.2], on: 0.09, off: 0.6, in: 0.7, out: -0.3, knit: 1, lidU: 0.5, lidD: 0.5, squeeze: 1, corner: -0.5, width: 0.65, open: 0.55, jaw: 0.2, grit: 1, flush: 0.15, roll: 0.14, pitch: 0.05, shake: 0.35, wide: -0.03 },
  anger: { at: [2.3, 1.2, 1.2, 1, 1.2], on: 0.16, off: 0.6, in: -1, out: 0.5, knit: 1, lidU: 0.3, lidD: 0.22, pupil: 0.82, blush: 0, flush: 1, corner: -0.75, width: 0.5, open: 0.5, jaw: 0.2, grit: 1, light: 0.95, pitch: 0.06, shake: 0.22, wob: 0.9, swirl: 2, pace: 3, blinks: 0.08 },
  defiance: { at: [1.2, 1.3, 0.8, 1.3, 1.2], on: 0.2, off: 0.6, inL: -0.9, inR: -0.5, outL: 0, outR: 0.95, knit: 0.4, lidU: 0.4, blush: 0.15, cornerL: -0.5, cornerR: 0.75, width: 0.15, open: 0.5, jaw: 0.1, grit: 1, pitch: -0.17, roll: -0.08, light: 0.9, blinks: 0.08 },
  mischief: { at: [1.2, 1.1, 1, 1.7, 1], on: 0.14, off: 0.4, inL: -0.35, outL: 0.1, inR: 0.35, outR: 1, lidUL: 0.2, lidDL: 0.35, lidDR: 0.15, lookX: 0.35, glint: 1.2, blush: 0.9, cornerL: 0.5, cornerR: 1, width: 0.25, jaw: 0.2, tongue: 1, roll: 0.13, light: 0.9 },
  pride: { at: [0.8, 1.2, 0.9, 1.3, 1.5], on: 0.3, off: 0.7, in: 0.2, out: 0.35, lidU: 0.8, lidD: 0.2, blush: 0.9, corner: 0.9, width: 0.35, press: 0.5, pitch: -0.2, wide: 0.05, size_: 1.06, light: 1, glow: 1.1 },
  cool: { at: [1, 1.5, 1.2, 1.2, 1], on: 0.2, off: 0.5, inL: -0.3, outL: -0.1, inR: 0.1, outR: 0.45, lidU: 0.52, blush: 0, cornerL: 0, cornerR: 0.75, width: 0.15, press: 0.4, pitch: -0.06, roll: -0.06, light: 0.75, wob: 0.25, blinks: 0.06 },
  awe: { at: [1, 1.8, 0.8, 1.3, 1], on: 0.3, off: 0.8, in: 0.9, out: 0.75, lidU: -0.1, size: 1.42, glint: 2, star: 0.6, blush: 0.9, corner: 0.35, width: -0.45, open: 0.3, jaw: 0.42, round: 0.75, lookY: -0.4, pitch: -0.09, light: 1.1, glow: 1.25, blinks: 0.05 },
  surprise: { at: [1.6, 1.8, 0.5, 1.7, 1.2], on: 0.07, off: 0.35, in: 1.1, out: 1.05, lidU: -0.3, size: 1.38, pupil: 0.5, blush: 0.2, corner: 0, width: -0.35, open: 0.6, jaw: 0.95, round: 1, light: 1.05, glow: 1.2, wide: -0.04, blinks: 0 },
  fear: { at: [1.7, 1.8, 1.3, 1.4, 1.4], on: 0.1, off: 0.7, in: 1.05, out: -0.35, knit: 0.35, lidU: -0.25, size: 1.3, pupil: 0.34, blush: 0, flush: -1, corner: -0.5, width: 0.7, open: 0.9, jaw: 0.24, grit: 0.9, wave: 0.62, shake: 1, light: 0.5, wide: -0.05, pace: 4, blinks: 0.5 },
  disgust: { at: [1.4, 1.1, 1, 1.7, 1], on: 0.2, off: 0.5, inL: -0.8, inR: -0.4, outL: -0.2, outR: 0.4, knit: 0.7, lidU: 0.3, lidDL: 0.5, lidDR: 0.25, lookX: -0.5, blush: 0, flush: -0.35, cornerL: -1, cornerR: -0.35, width: 0.05, jaw: 0.25, tongue: 0.75, roll: -0.13, light: 0.6 },
  resolve: { at: [1.7, 1.1, 0.8, 1.2, 1.2], on: 0.2, off: 0.6, in: -0.75, out: 0.45, knit: 0.5, lidU: 0.1, glint: 1.4, size: 1.05, blush: 0.4, corner: 0.05, width: 0.15, press: 1, pitch: 0.03, light: 1, wob: 0.25, swirl: 1.4, blinks: 0.05 },
  dream: { at: [0.8, 1.3, 0.9, 0.9, 1], on: 0.6, off: 1.2, in: 0.45, out: 0.1, lidU: 0.46, lookX: 0.3, lookY: -0.8, glint: 1.3, blush: 0.95, corner: 0.6, width: -0.25, open: 0.15, jaw: 0.1, round: 0.4, roll: -0.16, pitch: -0.05, light: 0.7, swirl: 1.6, pace: 1, breath: 0.03, blinks: 0.1 },
  bliss: { at: [0.7, 1.2, 1, 1.4, 0.9], on: 0.25, off: 0.6, in: 0.35, out: 0.2, lidD: 1, blush: 1.15, corner: 1, width: 0.55, light: 0.95, glow: 1.1, roll: 0.05, pace: 2 },
  weary: { at: [1, 1.5, 0.9, 1, 1.2], on: 0.7, off: 0.7, in: 0.35, out: -0.6, lidU: 0.64, lookY: 0.4, glint: 0.5, blush: 0.2, corner: -0.3, width: -0.2, open: 0.2, jaw: 0.1, pitch: 0.15, light: 0.4, glow: 0.45, wide: 0.07, drop: 0.045, pace: 0.9, breath: 0.045, wob: 0.15, blinks: 0.3 },
  confusion: { at: [1.6, 1.1, 0.8, 1.4, 1], on: 0.22, off: 0.4, inL: -0.55, outL: -0.25, inR: 0.75, outR: 1, lidUL: 0.28, size: 1.08, pupil: 0.86, lookX: 0.4, lookY: -0.4, blush: 0.3, cornerL: -0.55, cornerR: 0.25, width: -0.3, wave: 0.9, roll: 0.17, light: 0.65, swirl: 2.4, blinks: 0.5 },
  passion: { at: [1.6, 1.5, 0.9, 1.6, 1.4], on: 0.18, off: 0.5, in: 1, out: -0.35, knit: 0.4, lidU: 0.78, lidD: 0.22, blush: 0.9, corner: 0.15, width: 0.3, open: 0.5, jaw: 1, round: 0.4, teeth: 0.5, pitch: -0.2, light: 1.15, glow: 1.2, wob: 0.8, breath: 0.03, blinks: 0 },
};
export const FEELINGS = Object.keys(EMOTIONS);
const DIRECTION = Object.fromEntries(FEELINGS.map((n) => [n, vector(EMOTIONS[n])]));
const HOLD = Object.fromEntries(FEELINGS.map((n) => [n, EMOTIONS[n].at]));

const LEADS = 3.4; // how clearly the stronger one leads in a part of the face
const share = new Float64Array(PARTS.length);
const force = new Float64Array(PARTS.length);
/** The muscles of a mixture { joy: 0.6, longing: 0.4 }, written into `out`. In every part of the face the emotion that lives there
 *  leads and the others colour it; what is shown by more or less of one thing (tears, blush, trembling) adds up. */
export function blend(mix, out, rest = REST) {
  share.fill(0);
  force.fill(0);
  let any = false;
  for (const name in mix) {
    const k = mix[name];
    if (!(k > 0) || !DIRECTION[name]) continue;
    any = true;
    for (let p = 0; p < PARTS.length; p++) {
      const w = (k * HOLD[name][p]) ** LEADS;
      share[p] += w;
      force[p] += w * Math.min(1.25, k);
    }
  }
  if (!any) return out.set(rest), out;
  for (let i = 0; i < out.length; i++) {
    const p = PART[i];
    let v = 0;
    let least = 0;
    for (const name in mix) {
      const k = mix[name];
      const to = DIRECTION[name];
      if (!(k > 0) || !to) continue;
      v += ((k * HOLD[name][p]) ** LEADS / share[p]) * to[i];
      if (MOST[i]) least = Math.abs(k * (to[i] - rest[i])) > Math.abs(least) ? k * (to[i] - rest[i]) : least;
    }
    out[i] = MOST[i] ? rest[i] + least : rest[i] + (v - rest[i]) * (force[p] / share[p]);
  }
  return out;
}

/** Pulls single muscles on top of a mixture: { lidUR: 1 } or { corner: -0.4 }. */
export function pull(out, own) {
  const all = sided(own);
  for (const k in all) out[KEY[k]] = all[k];
  return out;
}

/** How a mixture comes and goes: its strongest part, `name`, sets the time. */
export function tempo(mix) {
  let [on, off, blinks, most, first] = [0.25, 0.6, 0.3, 0, ''];
  for (const name in mix) if (mix[name] > most && EMOTIONS[name]) {
    most = mix[name];
    first = name;
    ({ on, off, blinks = 0.3 } = EMOTIONS[name]);
  }
  return { on, off, blinks, name: first };
}

// ------------------------------------------------------------------ lips

/** Mouths of the vowels: [jaw, width, round, teeth, open]. */
const VOWEL = { a: [0.85, 0.2, 0.1, 0.5, 0.35], o: [0.5, -0.45, 0.85, 0, 0.3], u: [0.2, -0.75, 1, 0, 0.25], i: [0.16, 0.7, 0, 1, 0.3], e: [0.45, 0.5, 0, 0.8, 0.3], y: [0.14, 0.35, 0, 0.7, 0.25], m: [0, 0, 0, 0, 0] };
const MEDIAL = 'aeaeeeeeooeeoueeiuyyi'; // ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ
const GLIDES = { 9: 'oa', 10: 'oe', 14: 'ue', 15: 'ue', 16: 'ui', 19: 'yi' }; // two mouths in one syllable
const SHUT = new Set([6, 7, 8, 17]); // ㅁㅂㅃㅍ before the vowel
const ENDS = new Set([16, 17, 18, 26]); // and after it
const KANA = 'aiueo';

/** The mouths of one written character: { before: shut lips first, vowels: 'oa', after }; null when it has none of its own. */
export function mouthOf(ch) {
  const c = ch.codePointAt(0);
  if (c >= 0xac00 && c < 0xd7a4) {
    const n = c - 0xac00;
    const medial = Math.floor((n % 588) / 28);
    return { before: SHUT.has(Math.floor(n / 588)), vowels: GLIDES[medial] ?? (medial === 4 || medial === 6 ? 'o' : MEDIAL[medial]), after: ENDS.has(n % 28) };
  }
  if ((c >= 0x3041 && c <= 0x3096) || (c >= 0x30a1 && c <= 0x30f6)) {
    const roman = ch.normalize('NFD')[0].codePointAt(0) - (c > 0x30a0 ? 0x30a0 : 0x3040);
    if (roman === 0x53) return { before: true, vowels: 'm', after: false }; // ん
    const row = roman < 11 ? KANA[(roman - 1) >> 1] : roman < 0x23 ? KANA[((roman - 11) >> 1) % 5] : roman < 0x2a ? KANA[2 + (roman > 0x26) + (roman > 0x28)] : roman < 0x2f ? KANA[roman - 0x2a]
      : roman < 0x3e ? KANA[Math.floor((roman - 0x2f) / 3)] : roman < 0x43 ? KANA[roman - 0x3e] : roman < 0x49 ? 'auo'[(roman - 0x43) >> 1] : roman < 0x4e ? KANA[roman - 0x49] : 'a';
    return { before: roman >= 0x2f && roman < 0x43 && (roman >= 0x3e || ch !== ch.normalize('NFD')), vowels: row, after: false };
  }
  const l = ch.normalize('NFD')[0].toLowerCase();
  if ('aeiou'.includes(l)) return { before: false, vowels: l, after: false };
  if (l === 'y') return { before: false, vowels: 'i', after: false };
  if (l === 'w') return { before: false, vowels: 'u', after: false };
  if ('mbp'.includes(l)) return { before: true, vowels: 'm', after: false };
  if (l >= 'a' && l <= 'z') return null;
  return c > 0x2e80 ? { before: false, vowels: 'ae'[c % 2], after: false } : null;
}

const spoken = new WeakMap(); // line -> [time, mouth] in their order
function track(line) {
  let list = spoken.get(line);
  if (list) return list;
  spoken.set(line, (list = []));
  const letters = [...line.text.replace(/\s/g, '')];
  const at = line.chars;
  if (!at) return list;
  letters.forEach((ch, i) => {
    const m = mouthOf(ch);
    if (!m || at[i] == null) return;
    const t = at[i];
    const long = clamp((at[i + 1] ?? line.end ?? t + 0.4) - t, 0.05, 4);
    if (m.before) list.push([t - 0.05, 'm']);
    [...m.vowels].forEach((v, k) => list.push([t + (m.before ? 0.02 : 0) + k * Math.min(0.12, long * 0.4), v]));
    if (m.after && long > 0.14) list.push([t + long - 0.07, 'm']);
  });
  const end = line.end ?? (at.at(-1) ?? line.t) + 0.6;
  list.push([end, 'm']);
  return list;
}

const LIPS = ['jaw', 'width', 'round', 'teeth', 'open'];
/** The mouth that sings a line at a time, a little ahead as lips are; `k` is how much it is singing at all. */
export function lipsAt(line, t, out = { k: 0, jaw: 0, width: 0, round: 0, teeth: 0, open: 0 }) {
  const list = line && track(line);
  let to = null;
  if (list) for (const [at, v] of list) if (at <= t + 0.045) to = v;
  out.k = to && !(to === 'm' && t > list.at(-1)[0]) ? 1 : 0;
  if (to) LIPS.forEach((k, i) => (out[k] = VOWEL[to][i]));
  return out;
}

// ------------------------------------------------------------------ drawing

const VEC = 16;
// What lies on her is hidden where a hand or a leg of hers is nearer than it: `hidden` tells how much, for a point of the stage and a depth.
const MOST_NEAR = 14;
export const NEAR = `
uniform vec4 uN[${MOST_NEAR * 2}];
uniform int uNs;
uniform vec2 uFine; // the size of a pixel, and of a unit of her figure
float hidden(vec2 p, float z) {
  float k = 0.;
  for (int i = 0; i < uNs; i++) {
    vec4 a = uN[i * 2], b = uN[i * 2 + 1];
    vec2 ab = b.xy - a.xy;
    vec4 c = mix(a, b, clamp(dot(p - a.xy, ab) / max(dot(ab, ab), .01), 0., 1.));
    float d = length(p - c.xy);
    k = max(k, smoothstep(-.7, .7, (c.w - d) / uFine.x) * smoothstep(-2.2, 2.2, (c.z + sqrt(max(c.w * c.w - d * d, 0.)) - z) / uFine.y));
  }
  return k;
}`;
const near = new Float32Array(MOST_NEAR * 8);
/** Tells a shader with NEAR which of her limbs may be before something at x, y with the radius r and the depth z. */
export function before(gl, u, v, x, y, r, z, dpr) {
  const s = v.body.strokes;
  let n = 0;
  const end = v.body.count * 8;
  for (let k = 0; k < end && n < MOST_NEAR; k += 8) {
    const w = Math.max(s[k + 3], s[k + 7]);
    if (Math.max(s[k + 2], s[k + 6]) + w < z) continue;
    if (Math.min(s[k], s[k + 4]) - w > x + r || Math.max(s[k], s[k + 4]) + w < x - r || Math.min(s[k + 1], s[k + 5]) - w > y + r || Math.max(s[k + 1], s[k + 5]) + w < y - r) continue;
    for (let i = 0; i < 8; i++) near[n * 8 + i] = s[k + i];
    n++;
  }
  gl.uniform1i(u.uNs, n);
  if (n) gl.uniform4fv(u.uN, near);
  gl.uniform2f(u.uFine, 1 / dpr, v.data[40]);
}

const VERT = `#version 300 es
uniform vec4 uM; // her matrix
uniform vec4 uAt; // where she is, and the half size of the sheet in her units
uniform vec4 uView;
out vec2 vQ, vP;
void main() {
  vQ = (vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2. - 1.) * uAt.zw;
  vec2 p = vP = uAt.xy + vec2(uM.x * vQ.x + uM.z * vQ.y, uM.y * vQ.x + uM.w * vQ.y);
  gl_Position = vec4((p - uView.xy) / uView.zw * vec2(2, -2) + vec2(-1, 1), 0, 1);
}`;

const FRAG = `#version 300 es
precision highp float;
uniform vec4 uF[${VEC}];
uniform vec3 uC, uHot;
uniform vec4 uLips; // what they are painted with
uniform float uT, uPx, uHead, uR;
in vec2 vQ, vP;
${NEAR}
out vec4 outColor;
vec4 o = vec4(0);
void lay(vec3 c, float k) { k = clamp(k, 0., 1.); o = vec4(c * k, k) + o * (1. - k); }
float edge(float d) { return smoothstep(uPx * .7, -uPx * .7, d); }
float dot2(vec2 v) { return dot(v, v); }
float seg(vec2 p, vec2 a, vec2 b) { vec2 d = b - a; return length(p - a - d * clamp(dot(p - a, d) / dot(d, d), 0., 1.)); }
float heart(vec2 p) { // about one unit wide to each side
  p = vec2(abs(p.x), .56 - p.y) * vec2(.62, .6);
  return (p.y + p.x > 1. ? sqrt(dot2(p - vec2(.25, .75))) - .3536 : sqrt(min(dot2(p - vec2(0, 1)), dot2(p - .5 * max(p.x + p.y, 0.)))) * sign(p.x - p.y)) / .61;
}
float star(vec2 p, float r) {
  float a = atan(p.x, -p.y), n = 6.2831853 / 5.;
  a = abs(mod(a + n * .5, n) - n * .5);
  vec2 q = length(p) * vec2(cos(a), sin(a)), tip = vec2(r, 0), dip = r * .5 * vec2(cos(n * .5), sin(n * .5)), e = dip - tip;
  float s = e.x * (q.y - tip.y) - e.y * (q.x - tip.x);
  return seg(q, tip, dip) * (s > 0. ? -1. : 1.);
}
// The two edges of an eye at x (-1..1): the lids travel over the ball from the top and from the bottom; lean: the brow drags the upper one along.
vec2 lids(float x, float w, float h, vec2 shut, float lean) {
  float c = sqrt(max(0., 1. - x * x)), D = h * (1. - 2. * shut.y) * c;
  return vec2(min(h * (2. * shut.x - 1.) * c + lean * x * w * min(1., c * 2.), D), D);
}
// The two lips at x (-1..1): bend holds the heights of the corners, how far the mouth is open, how round it is; gap how far each lip goes.
vec2 lips(float x, vec4 bend, vec2 gap) {
  float n = max(0., 1. - x * x), c = mix(n, sqrt(n), .35 + .65 * bend.w), cor = mix(bend.x, bend.y, smoothstep(-1., 1., x));
  return cor * .55 - cor * vec2(cor < 0. ? 1. - .75 * bend.z : 1., cor < 0. ? 1. : 1. - .8 * bend.z) * n + vec2(-gap.x, gap.y) * c;
}

void eye(int s, vec2 q, vec3 ink) {
  vec4 e = uF[s], l = uF[2 + s], P = uF[4], X = uF[5];
  float vis = uF[14][s], side = s == 0 ? -1. : 1.;
  vec2 r = q - e.xy;
  if (vis < .01 || abs(r.x) > e.z + 12. || r.y < -e.w - 12.) return;
  float w = e.z, h = e.w, lean = l.w * (1. - l.x);
  vec2 at_ = lids(clamp(r.x / w, -1., 1.), w, h, l.xy, -side * lean);
  float U = at_.x, D = at_.y, d = 1e6, line = 1e6, lashes = 1e6;
  vec2 a = vec2(-w, lids(-1., w, h, l.xy, -side * lean).x), b = a;
  for (int i = 1; i <= 12; i++) {
    float x = -cos(float(i) * .2617994);
    vec2 y = lids(x, w, h, l.xy, -side * lean);
    vec2 up = vec2(x * w, y.x), down = vec2(x * w, y.y);
    float over = seg(r, a, up);
    d = min(d, min(over, seg(r, b, down)));
    line = min(line, over - 1.75 * sqrt(max(0., 1. - x * x * .8)));
    a = up;
    b = down;
  }
  vec2 tip = vec2(side * w, lids(side, w, h, l.xy, -side * lean).x); // two lashes at the outer end
  lashes = min(seg(r, tip, tip + vec2(side * 3.6, -2.6 + l.x * 3.4)), seg(r, tip + vec2(-side * 1.2, -1.2), tip + vec2(side * 1.9, -4.4 + l.x * 4.6))) - .8;
  if (abs(r.x) < w && r.y > U && r.y < D) d = -d;
  d -= 1.45;
  float squeeze = l.z;
  if (squeeze > .01) {
    vec2 g = vec2(-side * r.x, r.y);
    float v = min(seg(g, vec2(-w, -w * .56), vec2(w * .72, 0)), seg(g, vec2(w * .72, 0), vec2(-w, w * .56))) - 2.;
    d = mix(d, v, squeeze);
  }
  float shut = smoothstep(.7, .97, l.x + l.y);
  // tears first: they run out from under the lid
  if (X.w > .01) {
    float y = r.y - D * .5, reach_ = X.w * 62., mid = side * (1. + y * y * .0045), half_ = w * (.46 + .05 * sin(y * .35 - uT * 7.) + .12 * smoothstep(0., 40., y));
    float run = max(abs(r.x - mid) - half_, max(-y, y - reach_));
    float shine = .5 + .5 * sin(y * .42 - uT * 9. + r.x * .3);
    lay(vec3(.28, .6, .95), edge(run - .9) * .75 * vis * smoothstep(60., 53., length(q)));
    lay(mix(vec3(.62, .87, 1.), vec3(1), shine * .7), edge(run) * vis * smoothstep(60., 53., length(q)));
  }
  lay(uHot, exp(-max(d, 0.) * .28) * .35 * vis); // a little light around them keeps them readable on anything
  float asHeart = X.x, asStar = X.y, plain = 1. - max(asHeart, asStar);
  float big = max(w, h);
  if (plain > .01) {
    float bead = P.x, white = smoothstep(.98, .84, bead) * (1. - shut) * (1. - squeeze);
    vec2 off = vec2(P.y * w, P.z * h) * (1. - bead) * .8;
    vec2 u = (r - off) / (vec2(w, h) * mix(1., bead, white) + 1.45);
    float dl = length(u), db = dl < .001 ? -w : dl * (dl - 1.) / length(u / (vec2(w, h) * mix(1., bead, white) + 1.45));
    float all = edge(d) * vis * plain, m = mix(all, all * edge(max(db, d)), white);
    float tall = smoothstep(3., 8., (D - U)) * (1. - squeeze);
    if (white > .01) {
      lay(ink, edge(d - 1.) * vis * plain * white);
      lay(vec3(1), edge(d + .4) * vis * plain * white);
    }
    lay(ink + uC * .75 * smoothstep(-.1, 1.1, u.y) * smoothstep(1.05, .55, dl) * tall, m);
    vec2 a = u - vec2(-.27, -.4), b = u - vec2(.34, .36);
    vec2 flat_ = vec2(1., (h + 1.45) / (w + 1.45));
    float more = max(0., P.w - 1.);
    float k = smoothstep(.36 + more * .08, .27 + more * .08, length(a * flat_)) + .8 * smoothstep(.2 + more * .07, .1 + more * .07, length(b * flat_)) + more * smoothstep(.13, .06, length((u - vec2(.42, -.38)) * flat_)) + more * smoothstep(.12, .05, length((u - vec2(-.42, .42)) * flat_));
    lay(vec3(1), min(1., k) * m * min(1., P.w) * tall);
    if (X.z > .01) { // the water stands in them
      float level = D - (D - U) * .42 * X.z + sin(r.x * .55 + uT * 3.2) * .7;
      lay(vec3(.66, .88, 1.), smoothstep(-.8, .8, r.y - level) * all * .82 * tall);
      float fall = fract(uT * .32 + float(s) * .43), y = h * (1. - 2. * l.y) + 3. + max(0., fall - .35) * 74.;
      vec2 t = r - vec2(side * (w * .42 + max(0., fall - .35) * 7.), y);
      float size = 3.4 * smoothstep(0., .3, fall) * smoothstep(.02, .3, X.w) * (1. - X.w); // moist eyes are no tears: drops fall only where she cries
      float up = clamp(-t.y / max(size * 2.3, .1), 0., 1.); // round below, a point above
      float drop = t.y > 0. ? length(t) - size : max(abs(t.x) - size * (1. - up) * (1. + .35 * up), -t.y - size * 2.3);
      float seen = vis * smoothstep(1., .9, fall) * step(.3, size) * smoothstep(60., 53., length(q));
      lay(vec3(.25, .55, .92), edge(drop - .7) * seen * .8);
      lay(mix(vec3(.6, .86, 1.), vec3(1), smoothstep(1., -1.5, length(t + vec2(1.1, .8)) - .7)), edge(drop) * seen);
    }
  }
  // the edge of the upper lid follows it all the way, with its lashes and the fold above it
  if (squeeze < .99 && plain > .01) {
    float seen = vis * plain * (1. - squeeze);
    lay(ink, edge(min(line, lashes)) * seen);
    float fold = abs(length(vec2(0, r.y - U + 4.2 - 1.5 * (1. - l.x))) - .0) - .45;
    lay(ink, edge(fold) * smoothstep(w * .8, w * .3, abs(r.x)) * smoothstep(.12, .35, l.x) * .5 * seen);
  }
  if (asHeart > .01) {
    float beat = 1. + .09 * sin(uT * 7.), S = (big + 3.5) * beat;
    float dh = heart(r / S) * S;
    lay(vec3(1.), edge(dh - 1.7) * asHeart * vis * .9);
    lay(mix(vec3(1., .16, .36), vec3(.86, .02, .24), smoothstep(-S, S, r.y)), edge(dh) * asHeart * vis);
    lay(vec3(1), smoothstep(.2, .1, length((r / S - vec2(-.42, -.38)) * vec2(1., 1.3))) * asHeart * vis);
  }
  if (asStar > .01) {
    float S = (big + 2.2) * (1. + .06 * sin(uT * 5. + float(s)));
    float ds = star(r - vec2(0, 1.), S) - 1.6;
    lay(ink, edge(ds - 1.6) * asStar * vis);
    lay(mix(vec3(1., .93, .5), vec3(1., .72, .12), smoothstep(-S, S, r.y)), edge(ds) * asStar * vis);
    lay(vec3(1), smoothstep(.2, .1, length(r / S - vec2(-.2, -.3))) * asStar * vis);
  }
}

void brow(int s, vec2 q, vec3 ink) {
  vec4 b = uF[10 + s];
  float vis = uF[14][s];
  if (vis < .01) return;
  vec2 d = b.zw - b.xy;
  float t = clamp(dot(q - b.xy, d) / dot(d, d), 0., 1.);
  float r = length(q - b.xy - d * t + vec2(0, 2.6) * 4. * t * (1. - t)) - mix(2.5, 1.35, t) * uF[12].x;
  lay(uHot, exp(-max(r, 0.) * .5) * .3 * vis);
  lay(ink, edge(r) * vis);
}

void mouth(vec2 q, vec3 ink) {
  vec4 M = uF[6], K = uF[7], A = uF[8], T = uF[9];
  float vis = M.w, w = M.z;
  vec2 r = q - M.xy;
  if (vis < .01 || abs(r.x) > w + 8. || abs(r.y) > 40.) return;
  r.y += sin(r.x * .5 + uT * 9.) * T.y * 1.9;
  float gap = K.z + K.w, wide = smoothstep(2., 16., gap), round_ = A.x;
  vec4 bend = vec4(K.x, K.y, wide, round_);
  vec2 at_ = lips(clamp(r.x / w, -1., 1.), bend, K.zw);
  float U = at_.x, D = at_.y, d = 1e6;
  vec2 a = vec2(-w, lips(-1., bend, K.zw).x), b = a;
  for (int i = 1; i <= 12; i++) {
    float x = -cos(float(i) * .2617994);
    vec2 y = lips(x, bend, K.zw);
    vec2 up = vec2(x * w, y.x), down = vec2(x * w, y.y);
    d = min(d, min(seg(r, a, up), seg(r, b, down)));
    a = up;
    b = down;
  }
  if (abs(r.x) < w && r.y > U && r.y < D) d = -d;
  float pen = mix(1.7, 1.25, A.y) + round_ * .4;
  float inside = D - U;
  float pink = max(round_ * smoothstep(7., 1., inside), uLips.a);
  if (pink > .01) { // a mouth to be kissed has lips, and so has a painted one
    float full = 1.9 + uLips.a * 1.3 * smoothstep(1., .5, abs(r.x) / w);
    lay(mix(mix(vec3(1., .3, .42), uC, .15), uLips.rgb, uLips.a), edge(d - pen - full) * pink * vis);
    lay(vec3(1), smoothstep(1.1, .3, length((r - vec2(-w * .3, D + pen + full * .45)) / vec2(3.4, .9))) * uLips.a * .85 * vis);
  }
  lay(uHot, exp(-max(d - pen, 0.) * .45) * .22 * vis);
  lay(ink, edge(d - pen) * vis);
  float in_ = edge(d + .15) * vis * smoothstep(1.2, 3.2, gap);
  if (in_ > .01) {
    lay(mix(ink, vec3(.4, .04, .13), smoothstep(4., 12., inside)), in_);
    vec2 t = vec2(r.x / (w * .72), (r.y - D) / max(inside * .46, 1.));
    lay(mix(vec3(1., .5, .56), vec3(.93, .34, .44), smoothstep(-1., 0., t.y)), smoothstep(1.06, .94, length(t)) * smoothstep(5., 9., inside) * in_);
    float row = min(6., inside * .36) * A.z;
    if (A.z > .01) lay(vec3(1), edge(max(r.y - U - row, abs(r.x) - w * .86)) * in_ * step(.8, row));
    float grit = uF[15].x;
    if (grit > .01) {
      lay(vec3(1.), in_ * grit);
      float gaps = min(abs(abs(mod(r.x, 5.2) - 2.6) - 0.) , 9.);
      lay(ink, (edge(gaps - .38) * .7 + edge(abs(r.y - (U + D) * .5) - .45) * .9) * in_ * grit);
    }
  }
  if (A.w > .01) { // two teeth on the lower lip
    vec2 b = vec2(abs(r.x) - 2.1, r.y - D - .6);
    float tooth = length(max(abs(b) - vec2(1.2, 1.9), 0.)) - .8;
    lay(ink, edge(tooth - 1.) * A.w * vis);
    lay(vec3(1), edge(tooth) * A.w * vis);
  }
  if (T.x > .01) { // the tongue, out over the lip
    float at = w * .16, y0 = D - 2., reach_ = 9.5 * T.x;
    float tongue = seg(r, vec2(at, y0), vec2(at + 1., y0 + reach_)) - min(5.4, w * .5) * min(1., T.x * 1.4);
    float below = step(U + 1., r.y);
    lay(ink, edge(tongue - 1.5) * vis * below);
    lay(mix(vec3(1., .46, .54), vec3(.95, .32, .42), smoothstep(y0, y0 + reach_, r.y)), edge(tongue) * vis * below);
    lay(vec3(.74, .16, .28), edge(max(abs(r.x - at - .5) - .5, max(y0 - r.y, r.y - y0 - reach_ * .8))) * vis * .8 * smoothstep(.4, .8, T.x));
  }
}

void main() {
  vec2 q = vQ;
  float skin = smoothstep(60., 50., length(q));
  if (skin <= 0.) discard;
  vec3 ink = mix(vec3(.055, .045, .11), uC * .25, .35);
  vec4 G = uF[12], ck = uF[13];
  float flush_ = uF[14].w;
  if (abs(flush_) > .01) { // red up to the crown, or pale from it
    lay(flush_ > 0. ? vec3(1., .13, .1) : vec3(.62, .74, 1.), abs(flush_) * .72 * smoothstep(flush_ > 0. ? 16. : 8., -46., q.y) * skin);
  }
  for (int s = 0; s < 2; s++) {
    vec2 r = q - (s == 0 ? ck.xy : ck.zw);
    float vis = uF[14][s] * skin;
    vec2 g = r / vec2(9.5, 5.8);
    lay(mix(vec3(1., .36, .5), uC, .2), exp(-dot(g, g) * 1.3) * G.z * vis);
    if (G.w > .01) {
      float k = r.x + r.y * .55;
      float line = abs(mod(k + 2., 4.) - 2.) * .88 - .62;
      lay(vec3(.95, .16, .32), edge(max(line, max(abs(k) - 6.6, abs(r.y) - 3.4))) * G.w * vis);
    }
  }
  if (G.y > .35) { // the skin between the brows folds
    vec2 a = (uF[10].xy + uF[11].xy) * .5, r = q - a;
    float d = min(seg(r, vec2(-1.7, -2.5), vec2(-1.1, 2.5)), seg(r, vec2(1.7, -2.5), vec2(1.1, 2.5))) - .55;
    lay(ink, edge(d) * smoothstep(.35, .9, G.y) * min(uF[14].x, uF[14].y) * .75);
  }
  mouth(q, ink);
  eye(0, q, ink);
  eye(1, q, ink);
  brow(0, q, ink);
  brow(1, q, ink);
  outColor = o * uF[9].w * (1. - hidden(vP, uHead + uR * sqrt(max(0., 1. - dot(q, q) / 3600.))));
}`;

/** Draws the faces: one small sheet for each, over a body that is painted already. */
export class Mask {
  constructor(gl, parallel) {
    this.gl = gl;
    this.parallel = parallel;
    this.program = gl.createProgram();
    for (const [type, src] of [[gl.VERTEX_SHADER, VERT], [gl.FRAGMENT_SHADER, FRAG]]) {
      const s = gl.createShader(type);
      gl.shaderSource(s, src);
      gl.compileShader(s);
      gl.attachShader(this.program, s);
    }
    gl.linkProgram(this.program);
    this.at = null;
  }

  ready() {
    if (this.at) return true;
    const { gl, program } = this;
    if (this.parallel && !gl.getProgramParameter(program, this.parallel.COMPLETION_STATUS_KHR)) return false;
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getAttachedShaders(program).map((s) => gl.getShaderInfoLog(s)).join('\n') + gl.getProgramInfoLog(program));
    this.at = Object.fromEntries(['uM', 'uAt', 'uView', 'uF', 'uC', 'uHot', 'uLips', 'uT', 'uPx', 'uHead', 'uR', 'uN', 'uNs', 'uFine'].map((n) => [n, gl.getUniformLocation(program, n)]));
    return true;
  }

  draw(v, time, dpr, view) {
    if (!this.ready() || v.face[39] < 0.01) return;
    const { gl, at: u } = this;
    const [m, scale, c, a] = [v.headM, v.headR, v.color[2], v.color[0]];
    gl.useProgram(this.program);
    gl.uniform4fv(u.uM, m);
    gl.uniform4f(u.uAt, v.at.x, v.at.y, 60, 60);
    gl.uniform4f(u.uView, view.x, view.y, view.w, view.h);
    gl.uniform4fv(u.uF, v.face);
    gl.uniform3f(u.uC, c[0], c[1], c[2]);
    gl.uniform3f(u.uHot, a[0] * 0.45 + 0.55, a[1] * 0.45 + 0.55, a[2] * 0.45 + 0.55);
    const lips = v.wardrobe.lips;
    if (lips) gl.uniform4f(u.uLips, lips[0], lips[1], lips[2], 1);
    else gl.uniform4f(u.uLips, 0, 0, 0, 0);
    gl.uniform1f(u.uT, time % 1000);
    gl.uniform1f(u.uPx, 1 / dpr / scale);
    const z = v.body.at.head.z * v.data[40];
    gl.uniform1f(u.uHead, z);
    gl.uniform1f(u.uR, 60 * scale);
    before(gl, u, v, v.at.x, v.at.y, 60 * scale, z + 20 * scale, dpr);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }
}

/** Lays the muscles out on the ball of her head. `g` reads a muscle by its number, `on(x, y, eyes)` puts a point of the face on the ball
 *  into `spot` (x, y, how much is seen of it from the front, whether it is on this side). */
export function lay(face, g, on, spot, how) {
  const { k, apart, low, eyes, mouth, cheek, lid, joy, lips, out, small } = how;
  const sharp = (v) => { const x = clamp((v - 0.32) / 0.1, 0, 1); return x * x * (3 - 2 * x); }; // some things are there or not
  const [wide0, tall0] = [6.6 - 1.2, 9 - 1.2];
  const big = g(KEY.size) * eyes;
  const singing = lips.k;
  // eyes and brows
  for (let s = 0; s < 2; s++) {
    const side = s ? 1 : -1;
    on(side * apart, -3 + low, true);
    const [x, y, seen, front] = spot;
    let up = clamp(g(s ? KEY.lidUR : KEY.lidUL), -0.5, 1);
    let down = clamp(g(s ? KEY.lidDR : KEY.lidDL) + joy, 0, 1);
    const force_ = clamp(g(s ? KEY.squeezeR : KEY.squeezeL), 0, 1);
    const torn = Math.max(0, -up);
    up = Math.max(0, up);
    up += (1 - up) * lid * (1 - down * 0.5);
    if (up + down > 1) [up, down] = [up / (up + down), down / (up + down)];
    const closed = clamp((up + down - 0.75) / 0.25, 0, 1);
    const w = wide0 * big * (1 + closed * 0.42) * seen;
    const h = tall0 * big * (1 + torn * 0.45) * lerp(1, 0.72, closed);
    const inner = g(s ? KEY.inR : KEY.inL);
    const outer = g(s ? KEY.outR : KEY.outL);
    face[s * 4] = x;
    face[s * 4 + 1] = y;
    face[s * 4 + 2] = Math.max(1, w * k);
    face[s * 4 + 3] = Math.max(1, h * k);
    face[8 + s * 4] = up;
    face[9 + s * 4] = down;
    face[10 + s * 4] = sharp(force_ * closed);
    face[11 + s * 4] = clamp((outer - inner) * 0.3, -0.5, 0.5);
    face[56 + s] = front;
    // the brow stands over the eye and goes with it when it grows
    const knit = clamp(g(KEY.knit), 0, 1.2);
    const above = -3 + low - Math.max(8.2, 8.2 * big * (1 + torn * 0.3)) - 6.4 + lid * 1.6;
    const lift = (v) => (v > 0 ? v * 9.5 : v * 6.6);
    on(side * (apart - 8.6 + (1 - knit) * 1.2 - knit * 2.2), above - lift(inner) + knit * 1.8, true);
    face[40 + s * 4] = spot[0];
    face[41 + s * 4] = spot[1];
    on(side * (apart + 8.4), above + 1.4 - lift(outer), true);
    face[42 + s * 4] = spot[0];
    face[43 + s * 4] = spot[1];
    on(side * (apart + 12.5), 9 + low - Math.max(0, down - 0.3) * 2.5, false);
    face[52 + s * 2] = spot[0];
    face[53 + s * 2] = spot[1];
  }
  face[16] = clamp(g(KEY.pupil), 0.2, 1);
  face[17] = clamp(how.yaw * 1.8, -1, 1);
  face[18] = clamp(how.pitch * 1.8, -1, 1);
  face[19] = clamp(g(KEY.glint), 0, 2);
  face[20] = sharp(g(KEY.heart));
  face[21] = sharp(g(KEY.star)) * (1 - face[20]);
  face[22] = clamp(g(KEY.wet), 0, 1);
  face[23] = clamp(g(KEY.tear), 0, 1);

  // the mouth: the emotion shapes it, the vowel opens it
  const own = clamp(g(KEY.jaw), 0, 1.15);
  const sung = lips.jaw * (0.62 + 0.45 * own);
  const jaw = lerp(own, own * 0.22 + sung, singing);
  const width = lerp(g(KEY.width), g(KEY.width) * 0.55 + lips.width * 0.8, singing);
  const round = clamp(lerp(g(KEY.round), g(KEY.round) * 0.3 + lips.round, singing), 0, 1);
  const open = clamp(lerp(g(KEY.open), g(KEY.open) * 0.4 + lips.open, singing), 0, 1);
  const [cl, cr] = [clamp(g(KEY.cornerL) + joy * 0.4, -1.1, 1.1), clamp(g(KEY.cornerR) + joy * 0.4, -1.1, 1.1)];
  const mean = (cl + cr) / 2;
  const half = Math.max(3.2, (8.6 + (width > 0 ? width * 7.2 : width * 5.4) + Math.abs(mean) * 1.2) * (1 - round * 0.24)) * mouth;
  const drop = (jaw + joy * 0.25) * 19.5 * mouth;
  const crying = clamp(-mean, 0, 1); // a crying mouth opens upwards
  on((cr - cl) * 1.3, 14.5 + low - drop * 0.16, false);
  face[24] = spot[0];
  face[25] = spot[1];
  face[26] = half * k * spot[2];
  face[27] = spot[3];
  const flat = 1 - 0.55 * clamp(g(KEY.press), 0, 1) * (1 - singing) - round * 0.6;
  face[28] = -cl * 8.4 * mouth * k * Math.max(0.15, flat);
  face[29] = -cr * 8.4 * mouth * k * Math.max(0.15, flat);
  face[30] = (open * 3.4 + drop * lerp(0.12 + round * 0.3, 0.62, crying)) * k;
  face[31] = (open * 2.2 + drop * lerp(0.88 - round * 0.3, 0.4, crying)) * k;
  face[32] = round;
  face[33] = clamp(g(KEY.press), 0, 1) * (1 - singing);
  face[34] = clamp(lerp(g(KEY.teeth), Math.max(g(KEY.teeth) * 0.6, lips.teeth), singing), 0, 1);
  face[35] = clamp(g(KEY.bite), 0, 1) * (1 - singing);
  face[36] = clamp(g(KEY.tongue), 0, 1) * (1 - singing * 0.7);
  face[37] = clamp(g(KEY.wave), 0, 1.2) * k;
  face[38] = small;
  face[39] = out;
  face[48] = k * lerp(1, 1.15, clamp(g(KEY.knit), 0, 1));
  face[49] = clamp(g(KEY.knit), 0, 1);
  face[50] = clamp(g(KEY.blush) + joy * 0.4, 0, 1.7) * 0.62 * cheek;
  face[51] = clamp(g(KEY.hatch), 0, 1);
  face[58] = joy;
  face[59] = clamp(g(KEY.flush), -1, 1);
  face[60] = sharp(g(KEY.grit)) * (1 - singing * 0.8);
}
export const FACE_DATA = VEC * 4;

// ------------------------------------------------------------------ a feeling in time

const SWEEP = Float64Array.from(KEYS, (_, i) => 0.5 + ((i * 0.618034) % 1) * 1.3);
const SOFT = Float64Array.from(KEYS, (k) => ({ pupil: 0.03, lidUL: 0.05, lidUR: 0.05, size: 0.03, size_: 0, breath: 0, drop: 0, wide: 0, pitch: 0.015, roll: 0.02, tear: 0, wet: 0, heart: 0, star: 0, grit: 0, teeth: 0, tongue: 0, bite: 0, squeezeL: 0, squeezeR: 0, flush: 0, hatch: 0, shake: 0, pace: 0, glint: 0 })[k] ?? 0.055);
// What crosses a face for a fifth of a second before it changes: the brows jump, the lips close, the eyes look away or down.
const FLASHES = [{ in: 0.75, out: 0.8, lidU: -0.2 }, { press: 1, corner: 0.05, width: -0.25, lidU: 0.3 }, { lookX: 0.9, inR: 0.5, outR: 0.7 }, { lookX: -0.9, lidD: 0.35 }, { lookY: 0.9, lidU: 0.45, in: 0.4 }];

/** How long before its moment a face sets out, so that nine tenths of it are there by then. */
export const rise = (on) => 0.06 + on * 1.3;
/** The mixture on her face: it comes with its own speed, peaks at the moment asked for, lives while it is held, and goes. */
export class Feeling {
  constructor(random) {
    this.random = random;
    this.goal = Float64Array.from(REST);
    this.peak = new Float64Array(KEYS.length); // the muscles of the mixture that is meant
    this.odd = new Float64Array(KEYS.length); // how this time differs from every other time
    this.next = null;
    this.is = null;
    this.w = 24; // how fast the muscles follow, 1/s
    this.blinks = null;
  }

  /** `at`: when it is to be there, on her clock; `hold`: seconds it stays; `pull`: single muscles on top; `mix` null lets go. */
  show(mix, { at, hold = 2.5, pull: own = null }) {
    const { on, off, blinks, name } = tempo(mix);
    this.next = { mix, own, at, hold, on, off, blinks, name, start: at - rise(on), flash: null };
    if (this.is && this.is.name !== name && this.random() < 0.6) this.next.flash = FLASHES[Math.floor(this.random() * FLASHES.length)]; // a turn, not a shade
  }

  /** Where every muscle is pulled now. `mood` is what the face does when nothing is felt, or while she is `away` with somebody. */
  step(t, mood, away = false) {
    const { goal, peak, odd, next } = this;
    if (next && t >= next.start) {
      this.is = next;
      this.next = null;
      blend(next.mix, peak);
      if (next.own) pull(peak, next.own);
      const r = this.random;
      for (let i = 0; i < peak.length; i++) odd[i] = (r() - 0.5) * 2 * (0.22 * (peak[i] - REST[i]) * +(SOFT[i] > 0) + SOFT[i]);
    }
    const f = this.is;
    const flash = this.next?.flash && t > this.next.start - 0.2 ? this.next : null;
    if (f && !away && t < f.at + f.hold) {
      const age = t - f.at;
      const k = age < 0.25 ? 1.1 : lerp(0.86, 1.1, Math.exp((0.25 - age) * 3)); // it is strongest at its beginning
      for (let i = 0; i < goal.length; i++) goal[i] = REST[i] + (peak[i] - REST[i]) * k + odd[i] + SOFT[i] * Math.sin(t * SWEEP[i] + i);
      this.w = 2.6 / f.on;
      this.blinks = f.blinks;
    } else {
      goal.set(mood);
      this.w = f && t < f.at + f.hold + f.off * 2 ? 2.6 / f.off : 24;
      this.blinks = null;
      if (f && t > f.at + f.hold + f.off * 2) this.is = null;
    }
    if (flash) {
      pull(goal, flash.flash);
      this.w = 30;
    }
  }
}
