// Draws the space of a song: matter, light, shade, haze, sky, what is wet mirrors what stands on it, and lamps shine through the air. One WebGL2
// surface for everything of a song; the letters (ink.js) and Velody (velody.js) are drawn into the same picture. Metres, y up; colours are
// reckoned in linear light and shown through one curve, so that nothing burns out and nothing drops into plain black.
// One picture may show several scenes of different measure: the next one through an opening, one that lies on a thing of the other, one on its
// wall. Each is drawn with the camera in its own measure, so that no scene is ever too small or too large for the numbers.
import { noise } from './ink.js';
import { group, GROUPS, KINDS, STRIDE, SURFACES } from './forms.js';
import { SCENERY, SHOAL_FRAG, SHOAL_VERT, WORLDS } from './spectacle.js';

const SHADE = 2048; // points on a side of the picture in which the sun sees the place
const MOTES = 420;
export const CAST = ['head', 'toeL', 'toeR', 'footL', 'footR', 'kneeL', 'kneeR', 'elbowL', 'elbowR', 'tipL', 'tipR']; // spheres that move with her
const HALOS = 160;
// Units 0 to 2 are Velody's, 6 and 7 those of the letters.
const [SHADOW, MIRROR, HERS, PAINTED, MATTER] = [8, 9, 10, 11, 12];
const [BASE, ORM, GLOW] = [17, 18, 19]; // the pictures of a model
// The surfaces in matter.webp, one square under the other (tools/stage/matter.py), and which matter has which: [layer, how many metres a square covers,
// how much lighter and darker it makes, how far it is raised in metres]. One set for all songs: the colour comes from the song, so nothing is painted while he waits.
const SKINS = ['plaster', 'stone', 'concrete', 'marble', 'wood', 'metal', 'cloth', 'brick', 'asphalt', 'sand', 'snow', 'rust', 'velvet', 'paper'];
const SKIN = 512; // points on a side of a square
const WORN = { plaster: ['plaster', 1.3, 0.5, 0.005], stone: ['stone', 1.1, 0.75, 0.012], concrete: ['concrete', 1.9, 0.7, 0.004], marble: ['marble', 2.2, 0.45, 0], wood: ['wood', 0.7, 0.8, 0.002], planks: ['wood', 0.7, 0.8, 0.002],
  metal: ['metal', 0.6, 0.3, 0.0004], cloth: ['cloth', 0.35, 0.6, 0.002], stripes: ['cloth', 0.35, 0.5, 0.002], dots: ['cloth', 0.35, 0.5, 0.002], brick: ['brick', 0.45, 0.7, 0.004], asphalt: ['asphalt', 0.8, 0.9, 0.006],
  sand: ['sand', 0.9, 0.55, 0.004], snow: ['snow', 1.2, 0.2, 0.008], rust: ['rust', 1, 0.8, 0.005], velvet: ['velvet', 0.8, 0.55, 0.003], paper: ['paper', 0.7, 0.4, 0.0015] };
const TILE = 13; // four combined texture units after MATTER; the world uses eight fragment samplers in all
const FOCUS = 3;
const NOBODY = [0, 0, 0, 0];
const TINY = 0.002;
const NOWHERE = [0, 0, 0, -1]; // a cut that takes nothing away

const COMMON = `#version 300 es
precision highp float;
uniform vec3 uEye, uTop, uLow, uSun, uSunny, uFill, uZenith; uniform float uTime, uAir, uHush, uStart; // the air of a scene begins so far from the camera
vec3 sky(vec3 d) { return mix(uLow, uTop, pow(clamp(dot(d, uZenith), 0., 1.), .55)); }
vec3 glare(vec3 d) { float k = max(0., dot(d, uSun)); return uSunny * (pow(k, 9.) * .16 + pow(k, 90.) * .5); }
/** The air between here and there. */
float air(vec3 p) { float l = max(0., length(p - uEye) - uStart); return 1. - exp(-uAir * l * mix(1., .55, smoothstep(2., 26., p.y)) * smoothstep(0., 9., l)); }
vec3 toned(vec3 c) { c *= uHush; return clamp(c * (2.51 * c + .03) / (c * (2.43 * c + .59) + .14), 0., 1.); }
vec3 film(vec3 c) { return pow(toned(c), vec3(1. / 2.2)); }
float chance(vec2 p) { vec3 q = fract(vec3(p.xyx) * .1031); q += dot(q, q.yzx + 33.33); return fract((q.x + q.y) * q.z); }
`;
const GRAIN = `
uniform vec2 uSize; uniform vec4 uSung; uniform vec4 uSungIs; // where the line stands that is sung and how much it is, 0 to 1; half its width and height, and how light it may be behind its letters; less than nothing: how light it must be at least; and how long a metre is there
/** What lies behind the line that is sung stands back: behind light letters what is too bright is tamed, behind dark ones what is too dark is lifted, close around the words and only as far as reading needs it. */
float behind(vec3 p) {
  if (uSung.w <= 0.) return 0.;
  vec3 a = uSung.xyz - uEye, d = p - uEye; float l = dot(a, a), far = length(d), q = dot(d, a) / far, beyond = (far - sqrt(l)) / uSungIs.w;
  if (q <= .05 * uSungIs.w || beyond <= .1) return 0.;
  vec3 off = d / far * (l / q) - a;
  vec2 r = vec2(length(off.xz), abs(off.y)) / (uSungIs.xy + vec2(.3, .25) * uSungIs.w); r *= r; r *= r;
  if (r.x + r.y >= 5.0625) return 0.; // 1.5 to the fourth: most of the picture
  float edge = smoothstep(1.5, .9, sqrt(sqrt(r.x + r.y)));
  return uSung.w * edge * edge * (3. - 2. * edge) * smoothstep(.1, 1., beyond);
}
/** The light of a point as the screen wants it; behind the line that is sung whatever leaves the letters three times as light, or as dark, is not touched. */
vec3 back(vec3 c, float m) {
  vec3 seen = pow(c, vec3(1. / 2.2));
  if (m <= 0.) return seen;
  float to = abs(uSungIs.z), y = dot(c, vec3(.2126, .7152, .0722)) + 1e-4;
  if (uSungIs.z > 0. ? y <= to * .8 : y >= to) return seen;
  if (uSungIs.z > 0.) return seen * mix(1., pow(to * (1. - .2 * exp((.8 - y / to) * 5.)) / y, 1. / 2.2), m); // it keeps its colour
  return mix(seen, pow(c + (to - y) * .85, vec3(1. / 2.2)), m);
}
vec3 shown(vec3 c, vec3 p) { // the lens is a little darker towards its edge, and film has a grain; without it broad light would show steps
  vec2 q = gl_FragCoord.xy / uSize - .5;
  c = back(toned(c * (1. - .55 * dot(q, q))), behind(p));
  return c + (chance(gl_FragCoord.xy + fract(uTime) * 61.) - .5) * .016;
}`;

const WORLD_VERT = `${COMMON}
layout(location=0) in vec3 aP; layout(location=1) in vec4 aN; layout(location=2) in vec4 aC; layout(location=3) in uvec4 aM; layout(location=4) in vec2 aU; layout(location=5) in vec4 aL;
uniform mat4 uView, uShade, uMove; // uMove: how a thing has moved from where it was built
uniform vec2 uWind;
out vec3 vP, vN, vC, vL; out vec2 vU; out vec4 vS; flat out vec4 vM;
flat out int vTile;
void main() {
  vec3 p = aP;
  float w = aN.w; // wind
  float gust = .75 + .25 * sin(uTime * 1.35 + dot(p.xz, vec2(.6, .38)));
  p.xz += w * (uWind * gust * .065 + vec2(sin(uTime + p.x * .5 + p.y * .4), cos(uTime * .92 + p.z * .6)) * .085);
  vec3 n = aN.xyz;
  p = (uMove * vec4(p, 1.)).xyz; n = mat3(uMove) * n;
  vP = p; vN = n; vC = pow(aC.rgb, vec3(2.2)); vL = aL.rgb * aL.rgb * 8.; vU = aU;
  vTile = int(round(aC.a * 255.));
  vM = vec4(float(aM.x), float(aM.y) / 32., float(aM.z) / 255., float(aM.w) / 255.);
  vS = uShade * vec4(p + n * .05, 1.);
  gl_Position = uView * vec4(p, 1.);
}`;

/** How much of the sun reaches a point; the shader declares `uShadow` and `vS` before it. */
const SUNLIT = `float shade() {
  vec3 s = vS.xyz * .5 + .5;
  vec2 q = abs(s.xy - .5);
  float edge = smoothstep(.5, .44, max(q.x, q.y));
  if (edge <= 0. || s.z > 1.) return 1.;
  vec2 e = vec2(1.3 / ${SHADE}., 0.);
  s.z -= .0009;
  float l = texture(uShadow, s) * .28 + (texture(uShadow, s + vec3(e.xy, 0.)) + texture(uShadow, s - vec3(e.xy, 0.)) + texture(uShadow, s + vec3(e.yx, 0.)) + texture(uShadow, s - vec3(e.yx, 0.))) * .18;
  return mix(1., l, edge);
}`;

const kind = (name) => `${KINDS.indexOf(name)}.`;
/** The shader of all matter, or only of a `group` of it, and then for a place of which nothing is cut away: one that may throw points away has to be run for all that lies
 *  behind something else as well, which was a fifth of the whole picture. */
const WORLD_FRAG = (only) => {
  const is = (name) => (only === undefined || group(KINDS.indexOf(name)) === only ? `abs(k - ${kind(name)}) < .5` : 'false');
  return `${COMMON}${GRAIN}
precision highp sampler2DShadow;
uniform sampler2D uNoise, uMirror; uniform sampler2DShadow uShadow; uniform mediump sampler2DArray uMatter; uniform float uWorn;
const vec4 WORN[${KINDS.length}] = vec4[](${KINDS.map((k) => (WORN[k] ? `vec4(${[SKINS.indexOf(WORN[k][0]), 1 / WORN[k][1], ...WORN[k].slice(2)].map((v) => v.toFixed(5)).join()})` : 'vec4(0.)')).join()});
/** How much lighter or darker a surface is here, about -1 to 1. Two layers of it, turned and of another size, so that nobody finds the same spot again. */
float skin(vec2 u, float layer, bool grain) {
  float a = texture(uMatter, vec3(u, layer)).r;
  vec2 v = grain ? vec2(u.x * .63 + .41, u.y * .57 + .23) : vec2(u.x * .489 - u.y * .371, u.x * .371 + u.y * .489) + .37; // wood and brushed steel keep their direction
  float b = texture(uMatter, vec3(v, layer)).r;
  return ((a - .502) * .72 + (b - .502) * .62) * 2.;
}
uniform sampler2D uTile[${SURFACES.length}]; uniform vec4 uPattern;
flat in int vTile;
uniform vec4 uCut; uniform float uVeil, uWet, uPulse, uRich, uBeam, uLit; uniform vec4 uLamp[2]; uniform vec3 uLampC[2];
uniform vec2 uDrift;
uniform float uReef;
uniform vec4 uCaster[${CAST.length}]; uniform float uPresence;
in vec3 vP, vN, vC, vL; in vec2 vU; in vec4 vS; flat in vec4 vM;
out vec4 o;
vec3 bump(vec3 n, float h) {
  vec3 dx = dFdx(vP), dy = dFdy(vP), a = cross(dy, n), b = cross(n, dx);
  float det = dot(dx, a);
  return normalize(max(abs(det), 1e-9) * n - sign(det) * (dFdx(h) * a + dFdy(h) * b));
}
float line(float x, float w, float every) { float d = abs(fract(x / every + .5) - .5) * every, f = fwidth(x), W = max(w, f * .75); return (1. - smoothstep(W - f * .5, W + f * .5 + 1e-4, d)) * (w / W) * clamp(1.6 - f / (every * .3), 0., 1.); } // never thinner than a point; fainter instead
${SUNLIT}
// Trace from the receiving surface toward the sun against the drop and her limbs. The sun has width:
// the farther the blocker, the wider its penumbra. The other term is contact shade from the sky.
vec2 castShade(vec3 p, vec3 n) {
  vec2 occlusion = vec2(0.);
  if (uPresence <= 0.) return occlusion;
  vec3 to = uCaster[0].xyz - p;
  float r = uCaster[0].w;
  float alongBody = max(dot(to, uSun), 0.);
  vec3 miss = to - uSun * alongBody;
  if (dot(miss, miss) > 9. * r * r || alongBody > 12. * r) return occlusion;
  for (int i = 0; i < ${CAST.length}; i++) {
    vec4 ball = uCaster[i];
    if (ball.w <= 0.) continue;
    vec3 d = ball.xyz - p;
    float along = dot(d, uSun), d2 = dot(d, d);
    float ray = sqrt(max(0., d2 - along * along));
    float soft = .04 * ball.w + .09 * max(0., along);
    if (along > 0.) occlusion.x = max(occlusion.x, 1. - smoothstep(ball.w - soft, ball.w + soft, ray));
    float open = clamp(ball.w * ball.w / max(d2, 1e-6), 0., 1.);
    occlusion.y = max(occlusion.y, open * open * clamp(dot(n, d) / ball.w, 0., 1.));
  }
  return occlusion * uPresence * (1. - smoothstep(8. * r, 12. * r, length(to)));
}
void main() {
  ${only === undefined ? 'if (dot(vP, uCut.xyz) < uCut.w) discard;' : ''}
  float k = vM.x, glow = vM.y, shine = vM.z, own = vM.w;
  vec3 V = normalize(uEye - vP), n = normalize(vN);
  if (!gl_FrontFacing && !(${is('leaf')})) n = dot(n, V) < 0. ? -n : n;
  else if (dot(n, V) < 0. && (${is('cloth')})) n = -n;
  float far = length(uEye - vP), fine = uRich * clamp(1.6 - far / 26., 0., 1.);
  vec2 u = vU + own * 7.;
  vec4 big = texture(uNoise, u / 7.3), mid = texture(uNoise, u / 1.7 + .37), small = texture(uNoise, u * 1.9);
  vec3 c = vC; float rough = .82, metal = 0., h = 0., through = 0., wet = 0., clear = 0.;
  c *= .86 + .3 * big.r; // nothing is of one colour
  if (${is('plaster')}) { c *= .93 + .12 * mid.r; float run = texture(uNoise, vec2(u.x * .9, u.y * .05)).r; c *= 1. - .22 * smoothstep(.5, .75, run); h = mid.r * .012; }
  else if (${is('stone')}) { float r = floor(u.y / .62), j = max(line(u.y, .008, .62), line(u.x + mod(r, 2.) * .55, .008, 1.1)); c *= .78 + .4 * chance(vec2(floor((u.x + mod(r, 2.) * .55) / 1.1 + .5), r)) * .5 + .12 * mid.r; c *= 1. - .55 * j; h = mid.r * .02 + small.r * .006; }
  else if (${is('concrete')}) { float j = max(line(u.x, .006, 2.4), line(u.y, .006, 1.2)); c *= .85 + .2 * mid.r; c *= 1. - .4 * j; float run = texture(uNoise, vec2(u.x * .7, u.y * .04)).r; c *= 1. - .3 * smoothstep(.48, .72, run); h = mid.r * .012 + small.g * .001; rough = .7; }
  else if (${is('marble')}) { vec2 q = u * .22 + (mid.r - .5) * .35; float v = abs(texture(uNoise, q).r - .5) * 2.; c = mix(c * .55, c * 1.05, smoothstep(.0, .13, v)); c *= .92 + .1 * mid.b; rough = .22; }
  else if (${is('wood')}) { float r = floor(u.x / .19); vec4 g = texture(uNoise, vec2(u.x * 1.6 + r * .31, u.y * .11 + r * .57)); float j = line(u.x, .004, .19); c *= .66 + .5 * g.b + .16 * chance(vec2(r, 3.)); c *= 1. - .6 * j; h = g.b * .004; rough = .5; }
  else if (${is('metal')}) { metal = 1.; rough = .26 + .2 * mid.r; c *= .9 + .16 * texture(uNoise, vec2(u.x * .3, u.y * 7.)).b; h = small.r * .0012; }
  else if (${is('glass')}) { rough = .05; clear = 1.; }
  else if (${is('cloth')}) { c *= .82 + .25 * small.b; h = small.b * .003; rough = .95; through = .35; }
  else if (${is('brick')}) { float r = floor(u.y / .085), x = u.x + mod(r, 2.) * .12, j = max(line(u.y, .006, .085), line(x, .006, .24)); c *= .6 + .7 * chance(vec2(floor(x / .24 + .5), r)); c = mix(c, vec3(.32, .3, .28) * (vC.r + .4), j * .7); h = small.r * .004; }
  else if (${is('tile')}) { vec2 q = floor(u / .42 + .5); float j = max(line(u.x, .005, .42), line(u.y, .005, .42)); c *= .8 + .3 * chance(q); c *= 1. - .6 * j; rough = mix(.16, .8, j); wet = .35 * (1. - j); }
  else if (${is('asphalt')}) { c *= .6 + .7 * small.g * fine + .3 * mid.r + .1; h = small.g * .004 * fine; rough = .85; }
  else if (${is('sand')}) {
    float r = sin(u.x * 5. + mid.r * 6. + big.r * 9.); c *= .88 + .1 * r * fine + .2 * mid.r; h = r * .008 + small.g * .002;
    if (uReef > 0.) {
      vec2 q = vP.xz * .24 + vP.y * vec2(.12,.17);
      float a = texture(uNoise,q*.34 + uTime*vec2(.017,.009)).r;
      float b = texture(uNoise,q*.48 - uTime*vec2(.011,.021)).r;
      float lit = (1.-smoothstep(.0,.084,abs(a-b)))*uReef;
      c *= vec3(.63,.96,1.) + vec3(.27,.68,.58)*lit;
      c += vec3(.01,.12,.14)*lit*max(n.y,0.);
    }
  }
  else if (${is('leaf')}) { c *= .6 + .8 * own + .3 * chance(floor(u)); through = .8; rough = .6; }
  else if (${is('grass')}) { c *= .5 + .75 * clamp(vU.y, 0., 1.) + .3 * big.r; through = .5; }
  else if (${is('snow')}) { c = mix(c, vec3(1.), .1); h = big.r * .1 + mid.r * .03; rough = .6; if (small.g > .985 && fine > .3) glow += .5 * pow(max(0., dot(n, normalize(V + uSun))), 9.) * 6.; through = .25; }
  else if (${is('lacquer')}) { rough = .1; wet = .8; c *= .95 + .06 * mid.r; }
  else if (${is('plastic')}) { rough = .26 + .09 * mid.g; h = small.r * .0006; through = .08; }
  else if (${is('paper')}) { c *= .93 + .1 * small.b; h = small.b * .001; through = .4; }
  else if (${is('water')}) {
    vec2 wave = vP.xz - uDrift * .14;
    rough = .055 + .08 * mid.r; wet = 1.;
    h = (texture(uNoise, wave * .11 + uTime * .012).r + texture(uNoise, wave * .19 - uTime * .017).r) * .125 + texture(uNoise, wave * .7 + uTime * .03).r * .019;
    c *= .45 + .18 * big.r;
  }
  else if (${is('windows')}) {
    vec2 q = floor(vec2(u.x / 1.5, vU.y / 3.)), f = vec2(fract(u.x / 1.5), fract(vU.y / 3.));
    vec2 aa = fwidth(vec2(u.x / 1.5, vU.y / 3.)) + .01;
    float pane = smoothstep(.16, .16 + aa.x, f.x) * smoothstep(.84, .84 - aa.x, f.x) * smoothstep(.28, .28 + aa.y, f.y) * smoothstep(.86, .86 - aa.y, f.y) * step(abs(vN.y), .5);
    float r = chance(q + own * 91.), on = step(.62, r);
    c = mix(c * (.8 + .3 * mid.r), vec3(.03), pane); rough = mix(.85, .08, pane);
    glow = 0.;
    c += pane * on * mix(vec3(1., .62, .3), vec3(.75, .85, 1.), step(.93, r)) * (.35 + .8 * fract(r * 37.)) * (.7 + .3 * small.r);
  }
  else if (${is('ice')}) { rough = .12; through = .6; c = mix(c, vec3(.9, .97, 1.), .2 * mid.r); h = mid.r * .02; }
  else if (${is('rust')}) { float r = smoothstep(.35, .65, mid.r * .6 + big.r * .5); c = mix(c, vec3(.26, .09, .035), r); metal = 1. - r; rough = mix(.4, .95, r); h = r * .006 + small.r * .004; }
  else if (${is('glitter')}) { vec2 q = floor(u * 34.); float r = chance(q); metal = .8; rough = .35; if (fine > .02) glow += step(.86, r) * pow(max(0., sin(r * 400. + dot(V, vec3(31., 17., 23.)) * 2.4)), 14.) * 2.2 * fine; }
  else if (${is('stripes')}) { float r = abs(fract(u.x / .62) - .5) * 2., w = fwidth(u.x / .62) * 2. + .01; c = mix(c, mix(c, vec3(max(c.r, max(c.g, c.b)) + .12), .82), smoothstep(.5 - w, .5 + w, r)); c *= .9 + .14 * mid.r; rough = .7; through = .25; }
  else if (${is('checker')}) { vec2 q = floor(u / .9); float r = mod(q.x + q.y, 2.), j = max(line(u.x, .004, .9), line(u.y, .004, .9)); c = mix(c * .1, mix(c, vec3(.86), .35), r) * (.86 + .2 * mid.r) * (1. - .4 * j); rough = .16; wet = .5; }
  else if (${is('planks')}) { float r = floor(u.x / .24), y = u.y + chance(vec2(r, 1.)) * 3.; vec4 g = texture(uNoise, vec2(u.x * 1.3 + r * .37, u.y * .09 + r * .61)); float j = max(line(u.x, .006, .24), line(y, .006, 3.)); c *= .62 + .42 * g.b + .3 * chance(vec2(r, floor(y / 3. + .5))); c *= 1. - .7 * j; h = g.b * .003 - j * .004; rough = .46; }
  else if (${is('velvet')}) { c *= .55 + .2 * small.b; c += vC * pow(1. - max(0., dot(n, V)), 1.6) * .9; rough = .9; through = .15; }
  else if (${is('squares')}) { vec2 q = floor(u / 1.3), f = abs(fract(u / 1.3) - .5); float at = uTime * 1.7 + chance(q) * 3., beat = floor(at), on = mix(step(.62, chance(q + beat * vec2(17., 31.))), step(.62, chance(q + (beat + 1.) * vec2(17., 31.))), smoothstep(.65, 1., fract(at))), edge = smoothstep(.47, .455, max(f.x, f.y)); c *= .3; glow += edge * (on * (.5 + .5 * uPulse) + .05) * smoothstep(60., 14., far); rough = .14; wet = .55; }
  else if (${is('led')}) { vec2 q = floor(u / .16), f = fract(u / .16) - .5; float n1 = texture(uNoise, q * vec2(.011, .006) + vec2(uTime * .012, -uTime * .045)).r, on = smoothstep(.47, .6, n1 + .07 * uPulse); float dotted = mix(smoothstep(.46, .3, length(f)), .55, smoothstep(12., 30., far)); c *= .1; glow = glow * dotted * (.08 + on); rough = .3; }
  else if (${is('dots')}) { vec2 q = u / .5; q.x += .5 * mod(floor(q.y), 2.); float r = length(fract(q) - .5), w = fwidth(q.y) + .01; c = mix(mix(c, vec3(max(c.r, max(c.g, c.b)) + .12), .85), c, smoothstep(.27 - w, .27 + w, r)); rough = .6; }
  else if (${is('feather')}) { vec2 q = u / vec2(.3, .42); q.x += .5 * mod(floor(q.y), 2.); vec2 f = fract(q) - vec2(.5, 1.); float r = length(f * vec2(1., .9)); c *= .74 + .34 * smoothstep(.95, .3, r) - .16 * smoothstep(.04, .0, abs(f.x)); rough = .85; through = .45; }
  float pattern = vTile > 0 && vTile <= ${SURFACES.length} ? uPattern[vTile - 1] : 0.;
  float filled = uWet * (1. - smoothstep(.0, .12, abs(vP.y)));
  vec4 worn = WORN[int(k + .5)];
  if (uWorn > 0. && worn.z > 0. && pattern < 1. && far < 34.) {
    float s = skin(u * worn.y, worn.x, worn.x == ${SKINS.indexOf('wood')}. || worn.x == ${SKINS.indexOf('metal')}.) * uWorn * (1. - pattern) * (1. - smoothstep(16., 34., far));
    c *= clamp(1. + s * worn.z, .25, 1.8);
    h += s * worn.w * (1. - filled); rough = clamp(rough - s * .1 * (1. - filled), .04, 1.); // what is raised is worn smoother
  }
  if (pattern > 0. && far < 34.) {
    vec2 uv = u * (vTile == 1 ? .28 : vTile == 4 ? .86 : .55);
    vec3 weave = vec3(.5), mean = vec3(.5);
    ${SURFACES.map((_, i) => `if (vTile == ${i + 1}) { weave = texture(uTile[${i}], uv).rgb; mean = textureLod(uTile[${i}], vec2(.5), 10.).rgb; }`).join('\n    ')}
    float strength = pattern * (1. - smoothstep(16., 34., far));
    vec3 fibre = weave - mean;
    float grain = dot(fibre, vec3(.3, .59, .11));
    vec3 dye = clamp(.62 + .76 * mean + 2.3 * fibre + grain * 1.3, .14, 2.15);
    c = mix(c, vC * (.82 + .36 * big.r) * dye, strength);
    float relief = strength * uRich * (1. - filled);
    h = mix(h, grain * mix(.008, .0012, metal), relief);
    rough = clamp(rough - grain * .16 * relief, .05, 1.);
  }
  rough = mix(rough, .08, shine * .85); wet = max(wet, shine * .5);
  vec3 N = uRich > 0. ? bump(n, h * uRich) : n;
  N = normalize(mix(n, N, clamp(1.4 - far / 40., .15, 1.)));
  // A floor that is wet has dry places.
  float floorish = smoothstep(.12, .0, abs(vP.y)) * smoothstep(.8, .95, n.y);
  float pool = floorish * uWet * smoothstep(.66 - uWet * .31, .82 - uWet * .28, big.r * .7 + mid.r * .3 + uWet * .09);
  wet = max(wet * floorish, pool);
  c *= 1. - .45 * pool * (1. - metal); rough = mix(rough, .05, pool);

  float s = shade(), nl = dot(N, uSun);
  vec2 blocked = castShade(vP, n);
  s *= 1. - .86 * blocked.x;
  vec3 sun = uSunny * s * (max(0., nl) + through * .55 * max(0., -nl));
  vec3 base = mix(sky(vec3(0., .35 + n.y * .5, 0.)) * .6 + uFill, vL, uLit);
  vec3 lit = base * (.72 + .28 * dot(N, n)) + sun;
  for (int i = 0; i < 2; i++) { vec3 q = uLamp[i].xyz - vP; float d = dot(q, q); lit += uLampC[i] * (max(0., dot(N, q) / sqrt(d + .01)) * .8 + .2) * uLamp[i].w / (d + .8); }
  float grey = dot(base, vec3(.33));
  vec3 R = reflect(-V, N), H = normalize(V + uSun);
  float a = rough * rough + .002, nh = max(0., dot(N, H)), q = nh * nh * (a * a - 1.) + 1.;
  float spec = min(a * a / (q * q + 1e-5) * .25, 14.) * max(0., nl) * s;
  vec3 f0 = mix(vec3(${is('water')} ? .02 : .04), c, metal), F = f0 + (max(vec3(1. - rough), f0) - f0) * pow(1. - clamp(dot(N, V), 0., 1.), 5.);
  float open = clamp(grey / (dot(mix(uLow, uTop, .4) + uFill, vec3(.33)) + .02), .12, 1.4);
  vec3 env = (sky(R) * mix(1., .75, rough) + glare(R) * (1. - rough) * s) * open + base * .25;
  if (uRich > 0. && rough < .65) {
    float band = mix(.025, .38, rough * rough);
    float light = 1. - smoothstep(0., band, abs(R.y - .17));
    float edge = smoothstep(.55, .98, abs(R.x * uSun.z - R.z * uSun.x));
    env += (uLow + .35 * uSunny) * (light + edge * .3) * (.65 - rough) * open * uRich;
    for (int i = 0; i < 2; i++) {
      vec3 to = uLamp[i].xyz - vP;
      float d = dot(to, to), angle = max(0., dot(to, R) * inversesqrt(d + .0001));
      env += uLampC[i] * (uRich * uLamp[i].w * pow(angle, 3. / band) * 8. / (1. + d));
    }
  }
  vec3 col = c * (1. - metal) * lit + F * env * (metal > .5 ? 1.1 : 1.) + F * uSunny * spec * 3.;
  if (clear > 0.) { vec3 T = refract(-V, n, .75); float f = pow(1. - max(0., dot(n, V)), 2.); col = mix((sky(T) * 1.5 + glare(T) * 2. + uFill) * mix(vec3(1.), vC, .75) * 1.2 + base * vC * .25, c * lit + env, .12 + .75 * f) + uSunny * spec * 1.5; }
  if (wet > .01 && uBeam > .01) {
    vec2 at = gl_FragCoord.xy / uSize + (N.xz - n.xz) * vec2(.35, .8) * mix(.5, .12, clamp(far / 30., 0., 1.));
    vec3 m = textureLod(uMirror, at, 1.2 + rough * 4.).rgb;
    m = m * m * (1. + m * .9); // back into light, near enough
    float f = mix(${is('water')} ? .09 : .045, .96, pow(1. - clamp(dot(n, V), 0., 1.), 3.2));
    col = mix(col, m * mix(vec3(1.), vC * 3., .12), clamp(f * wet * uBeam * 1.15, 0., .92));
  }
  col *= 1. - .68 * blocked.y;
  col += vC * glow * (1. + uPulse * .15);
  float w = max(air(vP), uVeil);
  vec3 dir = -V;
  float up = dot(dir, uZenith);
  o = vec4(shown(mix(col, sky(dir - uZenith * (up - max(up, 0.) * w)) + glare(dir) * .8, w), vP), 1.);
}`;
};

const SHADOW_VERT = `#version 300 es
layout(location=0) in vec3 aP;
uniform mat4 uView;
void main() { gl_Position = uView * vec4(aP, 1.); }`;
const SHADOW_FRAG = `#version 300 es
precision lowp float;
void main() {}`;

// A model stands in many places at once: each place has the rows of its matrix and the light that was found for the shape it stands for.
const STAND = `layout(location=0) in vec3 aP; layout(location=3) in vec4 iX; layout(location=4) in vec4 iY; layout(location=5) in vec4 iZ;
uniform mat4 uView;`;
const CAST_VERT = `#version 300 es
${STAND}
void main() { vec4 q = vec4(aP, 1.); gl_Position = uView * vec4(dot(iX, q), dot(iY, q), dot(iZ, q), 1.); }`;
const PROP_VERT = `${COMMON}
${STAND}
layout(location=1) in vec3 aN; layout(location=2) in vec2 aU; layout(location=6) in vec4 iL;
uniform mat4 uShade, uMove;
out vec3 vP, vN; out vec2 vU; out vec4 vS; flat out vec4 vL;
void main() {
  vec4 q = vec4(aP, 1.);
  vec3 p = (uMove * vec4(dot(iX, q), dot(iY, q), dot(iZ, q), 1.)).xyz;
  vN = mat3(uMove) * vec3(dot(iX.xyz, aN), dot(iY.xyz, aN), dot(iZ.xyz, aN));
  vP = p; vU = aU; vL = iL;
  vS = uShade * vec4(p + normalize(vN) * .05, 1.);
  gl_Position = uView * vec4(p, 1.);
}`;
const PROP_FRAG = `${COMMON}${GRAIN}
precision highp sampler2DShadow;
uniform sampler2DShadow uShadow; uniform sampler2D uBase, uOrm, uEmit;
uniform vec3 uColor, uGlow, uStuff; // of the material: metal, rough, clear
uniform vec4 uCut; uniform float uVeil, uRich, uLit; uniform vec4 uLamp[2]; uniform vec3 uLampC[2];
in vec3 vP, vN; in vec2 vU; in vec4 vS; flat in vec4 vL;
out vec4 o;
${SUNLIT}
void main() {
  if (dot(vP, uCut.xyz) < uCut.w) discard;
  vec3 V = normalize(uEye - vP), n = normalize(vN);
  if (!gl_FrontFacing && dot(n, V) < 0.) n = -n;
  vec3 c = uColor * texture(uBase, vU).rgb, orm = texture(uOrm, vU).rgb;
  float metal = uStuff.x * orm.b, rough = clamp(uStuff.y * orm.g, .05, 1.);
  float s = shade(), nl = dot(n, uSun);
  vec3 base = mix(sky(vec3(0., .35 + n.y * .5, 0.)) * .6 + uFill, vL.rgb, uLit * vL.a);
  vec3 lit = base + uSunny * s * max(0., nl);
  for (int i = 0; i < 2; i++) { vec3 q = uLamp[i].xyz - vP; float d = dot(q, q); lit += uLampC[i] * (max(0., dot(n, q) / sqrt(d + .01)) * .8 + .2) * uLamp[i].w / (d + .8); }
  vec3 R = reflect(-V, n), H = normalize(V + uSun);
  float a = rough * rough + .002, nh = max(0., dot(n, H)), q = nh * nh * (a * a - 1.) + 1.;
  float spec = min(a * a / (q * q + 1e-5) * .25, 14.) * max(0., nl) * s;
  vec3 f0 = mix(vec3(.04), c, metal), F = f0 + (max(vec3(1. - rough), f0) - f0) * pow(1. - clamp(dot(n, V), 0., 1.), 5.);
  float open = clamp(dot(base, vec3(.33)) / (dot(mix(uLow, uTop, .4) + uFill, vec3(.33)) + .02), .12, 1.4);
  vec3 env = (sky(R) * mix(1., .75, rough) + glare(R) * (1. - rough) * s) * open + base * .25;
  // bare metal keeps some of its colour where there is little to mirror, as in a dark hall
  vec3 col = c * lit * (1. - metal * .65) + F * env * (metal > .5 ? 1.1 : 1.) + F * uSunny * spec * 3. + uGlow * texture(uEmit, vU).rgb;
  if (uStuff.z > 0.) { vec3 T = refract(-V, n, .75); float f = pow(1. - max(0., dot(n, V)), 2.); col = mix((sky(T) * 1.5 + glare(T) * 2. + uFill) * c * 1.2, c * lit + env, .12 + .75 * f) + uSunny * spec * 1.5; }
  float w = max(air(vP), uVeil);
  vec3 dir = -V;
  float up = dot(dir, uZenith);
  o = vec4(shown(mix(col, sky(dir - uZenith * (up - max(up, 0.) * w)) + glare(dir) * .8, w), vP), 1.);
}`;

// Draw the out-of-focus image against the world's depth, before the singer and text. The depth buffer is never copied or replaced.
const FOCUS_VERT = `#version 300 es
uniform float uPlane;
void main() {
  vec2 xy = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 4. - 1.;
  gl_Position = vec4(xy, uPlane, 1.);
}`;
const FOCUS_FRAG = `#version 300 es
precision highp float;
uniform sampler2D uScene;
uniform vec2 uSize; uniform float uRadius, uOpacity;
out vec4 o;
void main() {
  vec2 p = gl_FragCoord.xy, stepSize = 1. / vec2(textureSize(uScene, 0));
  vec3 sum = texture(uScene, p * stepSize).rgb * 2.;
  vec2 arm = vec2(uRadius, 0.);
  for (int i = 0; i < 6; i++) {
    sum += texture(uScene, clamp(p + arm, vec2(.5), uSize - .5) * stepSize).rgb;
    arm = mat2(.5, .8660254, -.8660254, .5) * arm;
  }
  o = vec4(sum * (.125 * uOpacity), uOpacity);
}`;

const SKY_VERT = `#version 300 es
uniform mat4 uBack;
out vec3 vD;
void main() { vec2 p = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 4. - 1.; vec4 a = uBack * vec4(p, 1., 1.); vD = a.xyz / a.w; gl_Position = vec4(p, 1., 1.); }`;
const SKY_FRAG = `${COMMON}${GRAIN}
uniform sampler2D uNoise; uniform vec4 uHeaven; // stars, clouds, disc, its size
uniform float uPulse, uLift;
uniform vec2 uDrift; uniform float uShaft;
in vec3 vD; out vec4 o;
void main() {
  vec3 d = normalize(vD - uEye);
  if (uLift > .5) d.y = -d.y;
  vec3 c = sky(d);
  d = normalize(d + (vec3(0., 1., 0.) - uZenith) * dot(d, uZenith));
  if (uHeaven.x > 0. && d.y > 0.) {
    vec2 q = d.xz / (abs(d.y) + .35) * 60.; vec2 i = floor(q);
    float r = chance(i), l = length(fract(q) - .5 - (vec2(chance(i + 3.), chance(i + 7.)) - .5) * .7);
    c += smoothstep(.09, .02, dot(uTop, vec3(.33))) * step(1. - uHeaven.x * .16, r) * smoothstep(.13, .0, l) * (.5 + .5 * sin(uTime * (1. + r * 3.) + r * 90.)) * smoothstep(.02, .3, d.y) * 1.6 * fract(r * 71.);
  }
  float disc = 0.;
  if (uHeaven.z > 0.) { float a = acos(clamp(dot(d, uSun), -1., 1.)), wide = uHeaven.w * mix(3.2, 1., smoothstep(.12, .6, uSun.y)); disc = smoothstep(wide, wide * .95, a); c += disc * uSunny * uHeaven.z * (.8 + .3 * texture(uNoise, d.xy * 3.).r); c += uSunny * exp(-a * 7.) * .3; }
  if (uHeaven.y > 0. && d.y > .01) {
    vec2 q = d.xz / (d.y + .12) - uDrift * .007;
    float n = texture(uNoise, q * .045 + uTime * .0007).r * .62 + texture(uNoise, q * .13 - uTime * .0011).r * .28 + texture(uNoise, q * .41).r * .1;
    float e = smoothstep(.62 - uHeaven.y * .3, .8 - uHeaven.y * .22, n) * smoothstep(.0, .22, d.y);
    vec3 lit = mix(uLow * 1.1, uTop * .6 + uSunny * .25, .45) + uSunny * pow(max(0., dot(d, uSun)), 5.) * .5;
    c = mix(c, lit, e * .75);
    if (uShaft > 0.) {
      vec3 beam = normalize(d - uSun + vec3(.0001));
      float slit = texture(uNoise, beam.xz * .87 + uDrift * .0007).r;
      c += uSunny * smoothstep(.36, .75, slit) * pow(max(0., dot(d, uSun)), 4.) * uShaft * .24;
    }
  }
  c += glare(d) * (1. - smoothstep(.0, .6, uAir * 12.) * .3);
  o = vec4(shown(c, uEye + normalize(vD - uEye) * 900.), 1.);
}`;

const HALO_VERT = `${COMMON}
layout(location=0) in vec4 aAt; layout(location=1) in vec4 aColor;
uniform mat4 uView; uniform vec3 uRight, uUp; uniform float uPulse;
out vec2 vQ; out vec4 vC; out vec3 vP;
void main() {
  vec2 q = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2. - 1.;
  float far = length(aAt.xyz - uEye);
  vec3 to = normalize(uEye - aAt.xyz);
  float r = aAt.w * (1. + .05 * uPulse);
  vQ = q; float before = dot(aAt.xyz - uEye, cross(uUp, uRight)); // it goes before it is behind the lens
  vC = vec4(aColor.rgb, aColor.a * (1. - air(aAt.xyz)) * smoothstep(.6, 3., far) * smoothstep(0., 1. + r * .6, before));
  vP = aAt.xyz + (uRight * q.x + uUp * q.y) * r;
  gl_Position = uView * vec4(vP + to * min(aAt.w * .25, far * .4), 1.);
}`;
const HALO_FRAG = `${COMMON}${GRAIN} // a piece of a beam comes with less than no glow and has no core
in vec2 vQ; in vec4 vC; in vec3 vP; out vec4 o;
void main() { float l = length(vQ); float a = vC.a < 0. ? -pow(max(0., 1. - l * l), 2.) : pow(max(0., 1. - l), 2.6) * .55 + exp(-l * 11.) * .5; a *= vC.a * (1. - .85 * step(0., uSungIs.z) * behind(vP)); o = vec4(pow(vC.rgb, vec3(.5)) * a * uHush, 0.); }`;

const MOTE_VERT = `${COMMON}
uniform mat4 uView; uniform vec3 uRight, uUp; uniform vec4 uFlow; uniform float uKind, uPixel; // where they drift, and how large they are
uniform vec4 uWeather; // horizontal distance travelled, streak length and opacity
uniform float uCount;
out vec2 vQ; out float vA; flat out float vR;
float r(float i, float k) { return fract(sin(i * 12.9898 + k * 78.233) * 43758.5453); }
void main() {
  float i = float(gl_InstanceID), a = r(i, 1.);
  vec3 room = vec3(26., 13., 26.);
  vec3 motion = vec3(uWeather.x, uFlow.y * uTime, uWeather.y);
  vec3 p = vec3(a, r(i, 2.), r(i, 3.)) * room + motion * (.6 + .8 * r(i, 4.));
  if (uKind == 2. || uKind == 0.) p += vec3(sin(uTime * .7 + i), sin(uTime * .5 + i * 2.), cos(uTime * .6 + i)) * .35;
  vec3 middle = uEye + cross(uUp, uRight) * 9.;
  p = middle + mod(p - middle + room * .5, room) - room * .5;
  vec2 q = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2. - 1.;
  float far = length(p - uEye), size = uFlow.w * (.6 + .9 * r(i, 5.));
  float s = sin(uTime * (1. + a * 2.) + i), c = cos(uTime * (1. + a * 2.) + i);
  vec3 x = uRight, y = uUp;
  if (uKind > 3.5 && uKind < 5.5) { x = uRight * c + uUp * s * .7; y = uUp * c - uRight * s * .5 + cross(uRight, uUp) * s * .6; } // leaves turn over
  if (uKind == 1.) {
    vec3 axis = normalize(uFlow.xyz);
    x = uRight * dot(axis, uUp) - uUp * dot(axis, uRight);
    y = axis * uWeather.z * (.72 + .56 * a);
  }
  float least = uPixel * far; // never thinner than a point of the screen; it gets fainter instead
  float wide = max(size, least);
  vQ = q; vR = a; vA = uWeather.w * (size / wide) * smoothstep(.5, 2., far) * (1. - smoothstep(9., 13., far)) * smoothstep(.03, .3, p.y) * (1. - air(p));
  vA *= smoothstep(0., 40., uCount - i);
  gl_Position = uView * vec4(p + x * q.x * wide + y * q.y * wide, 1.);
}`;
const MOTE_FRAG = `${COMMON}
uniform vec3 uTint; uniform float uKind;
in vec2 vQ; in float vA; flat in float vR; out vec4 o;
void main() {
  float l = length(vQ), a = 1. - smoothstep(.1, 1., l);
  if (uKind == 2.) a *= .74 + .26 * cos(6. * atan(vQ.y, vQ.x + .0001));
  if (uKind == 4.) a = 1. - smoothstep(.74, 1., length(vec2(vQ.x * 1.28, vQ.y + .32 * abs(vQ.x))));
  if (uKind == 5.) a = (1. - smoothstep(.76, 1., abs(vQ.x) * 1.35 + vQ.y * vQ.y)) * (.65 + .35 * smoothstep(.0, .09, abs(vQ.x)));
  if (uKind > .5 && uKind < 1.5) a = (1. - vQ.x * vQ.x) * (1. - vQ.y * vQ.y) * .5;
  a *= vA;
  if (uKind == 7.) {
    float rim = smoothstep(.54,.85,l) * (1. - smoothstep(.86,1.,l));
    float pearl = 1. - smoothstep(.04,.23,length(vQ - vec2(-.34,.58)));
    a = vA * (rim * (.45+.25*vQ.y) + pearl*.87);
  }
  vec3 c = film(uTint * (.7 + .6 * vR));
  o = vec4(c * a, uKind > 5.5 || uKind < .5 ? a * .0 : a);
}`;

// An opening: where it can be seen the picture is given free for what lies behind it.
const PANE_VERT = `#version 300 es
uniform mat4 uView; uniform vec3 uAt, uX, uY;
out vec2 vQ;
void main() { vec2 q = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2. - 1.; vQ = q; gl_Position = uView * vec4(uAt + uX * q.x + uY * q.y, 1.); }`;
const PANE_FRAG = `#version 300 es
precision highp float;
uniform float uShape, uTime; in vec2 vQ; out vec4 o;
void main() {
  vec2 q = vQ;
  if (uShape < .5) { if (dot(q, q) > 1.) discard; }
  else if (uShape < 1.5) {}
  else if (uShape < 2.5) { if (q.y > .2 && length(vec2(q.x, (q.y - .2) / .8)) > 1.) discard; } // an arch
  else if (uShape < 3.5) { if (!(length(q - vec2(0., .38)) < .58 || (q.y < .3 && abs(q.x) < .26 + .2 * (.3 - q.y)))) discard; } // a keyhole
  else { float a = atan(q.y, q.x); if (length(q) > .86 + .07 * sin(a * 3. + 1.) + .05 * sin(a * 5. + uTime * .3)) discard; } // a pool
  o = vec4(0.);
}`;
export const SHAPES = ['round', 'square', 'arch', 'keyhole', 'pool'];

const CARD_VERT = `${COMMON}
uniform mat4 uView; uniform vec3 uAt, uX, uY; uniform vec4 uPart;
out vec2 vQ; out vec3 vP;
void main() { vec2 q = vec2(gl_VertexID & 1, gl_VertexID >> 1); vQ = mix(uPart.xy, uPart.zw, q); vP = uAt + uX * (q.x - .5) + uY * (q.y - .5); gl_Position = uView * vec4(vP, 1.); }`;
const CARD_FRAG = `${COMMON}
uniform sampler2D uPicture; uniform vec4 uLit, uPart; uniform vec2 uSide; uniform float uKind; uniform vec4 uCut;
uniform float uFlat;
uniform vec2 uShade; // a shadow of what is in the picture: how dark, and how soft in parts of its size; without softness only a round patch
in vec2 vQ; in vec3 vP; out vec4 o;
void main() {
  if (dot(vP, uCut.xyz) < uCut.w) discard;
  if (uShade.x > 0.) {
    vec2 q = (vQ - uPart.xy) / (uPart.zw - uPart.xy); float a = 0.;
    if (uShade.y <= 0.) { q = q * 2. - 1.; a = max(0., 1. - dot(q, q)); a *= a; }
    else {
      vec2 e = (uPart.zw - uPart.xy) * uShade.y * (.25 + q.y); // the farther from the feet the softer
      for (int i = 0; i < 9; i++) a += texture(uPicture, clamp(vQ + e * vec2(float(i % 3 - 1), float(i / 3 - 1)), uPart.xy, uPart.zw)).a;
      a = smoothstep(.1, .9, a / 9.) * (1. - .45 * q.y);
    }
    o = vec4(0., 0., 0., a * uShade.x * (1. - air(vP))); return;
  }
  vec4 c = texture(uPicture, vQ);
  if (uKind > .5) { // a painted picture in its place
    vec2 q = min(vQ, 1. - vQ); float w = air(vP);
    vec3 l = pow(c.rgb, vec3(2.2)) * uLit.rgb;
    o = vec4(film(mix(l, sky(normalize(vP - uEye)), max(w, 1. - uLit.a))), 1.); return;
  }
  if (uFlat > 0.) {
    vec2 stepSize = (uPart.zw - uPart.xy) / 70.;
    vec2 sampleAt = uPart.xy + (floor((vQ - uPart.xy) / stepSize) + .5) * stepSize;
    vec4 icon = texture(uPicture, sampleAt);
    float key = dot(icon.rgb, vec3(.23,.58,.19)) / max(.01,icon.a);
    vec3 ink = key > .91 ? vec3(1.,.99,.81) : key > .76 ? vec3(1.,.77,.47) : key > .56 ? vec3(.33,.98,.87) : key > .39 ? vec3(.12,.45,.78) : vec3(.08,.045,.21);
    float alpha = smoothstep(.22,.45,icon.a);
    c = mix(c, vec4(ink * alpha, alpha), uFlat);
  }
  float w = air(vP) * .8;
  vec2 q = (vQ - uPart.xy) / (uPart.zw - uPart.xy) * 2. - 1.;
  c.rgb *= mix(uLit.rgb * (1. + .42 * clamp(dot(q, uSide), -1., 1.)), vec3(1.), uFlat);
  c.rgb = mix(c.rgb, film(uLow) * c.a, w);
  o = c;
}`;

// ---------------------------------------------------------------- numbers for the graphics card

const mul = (a, b, out = new Float32Array(16)) => {
  for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) {
    let s = 0;
    for (let k = 0; k < 4; k++) s += a[k * 4 + r] * b[c * 4 + k];
    out[c * 4 + r] = s;
  }
  return out;
};
const linear = (hex) => [1, 3, 5].map((k) => (parseInt(hex.slice(k, k + 2), 16) / 255) ** 2.2);
/** Where a thing that moves is at a second of the song. It begins at `from` and, when that is known, ends at `till`. */
export function moved({ kind, from = -20, till = Infinity, x, y, z, yaw, high, half, seed }, time, pulse, out) {
  const t = Math.max(0, Math.min(time, till) - from);
  const about = (a, px, py, pz, ax, az) => { // by an angle round a level axis, or round the upright
    const [c, s] = [Math.cos(a), Math.sin(a)];
    const up = !ax && !az;
    const [xx, xy, xz, yy, yz, zz] = up ? [c, 0, -s, 1, 0, c] : [ax * ax * (1 - c) + c, az * s, ax * az * (1 - c), c, ax * s, az * az * (1 - c) + c];
    out.set(up ? [xx, 0, xz, 0, 0, 1, 0, 0, s, 0, zz, 0] : [xx, xy, xz, 0, -az * s, yy, ax * s, 0, xz, -ax * s, zz, 0]);
    out[15] = 1;
    for (let k = 0; k < 3; k++) out[12 + k] = [px, py, pz][k] - out[k] * px - out[4 + k] * py - out[8 + k] * pz;
    return out;
  };
  if (kind === 'turning') { // it takes three seconds to come to its speed
    const ease = (v) => (v <= 0 ? 0 : v < 3 ? (v * v) / 6 : v - 1.5);
    return about(-0.45 * ease(t), x, y, z, 0, 0);
  }
  if (kind === 'swinging') return about(0.24 * Math.min(1, t / 3) * Math.sin(time * 1.4 + seed), x, y, z, Math.sin(yaw), Math.cos(yaw));
  if (kind === 'toppling') { // over its edge, to its own right, faster and faster, and it rocks once
    const u = t / (0.75 + high * 0.05);
    const a = u < 1 ? 1.5 * u * u * u : 1.5 - 0.1 * Math.exp(-(u - 1) * 5) * Math.abs(Math.sin((u - 1) * 7));
    const [rx, rz] = [Math.cos(yaw), -Math.sin(yaw)];
    return about(-a, x + rx * half, y, z + rz * half, Math.sin(yaw), Math.cos(yaw));
  }
  out.set(STILL);
  if (kind === 'growing' || kind === 'shrinking') { // on its foot, over some ten seconds
    const u = Math.min(1, t / 10);
    const k = 0.18 + 0.82 * (kind === 'growing' ? u * u * (3 - 2 * u) : 1 - u * u * (3 - 2 * u));
    out[0] = out[5] = out[10] = k;
    out[12] = x * (1 - k); out[13] = y * (1 - k); out[14] = z * (1 - k);
    return out;
  }
  if (kind === 'rising') { // out of the ground
    const u = Math.min(1, t / (1.2 + high * 0.08));
    out[13] = -(high + 0.2) * (1 - u) ** 3;
  } else out[13] = kind === 'floating' ? Math.sin(time * 0.8 + seed) * 0.22 : pulse * 0.16;
  return out;
}
const TINT = { snow: [1.15, 1.22, 1.36], rain: [.55, .7, .88], leaves: [.43, .24, .055], petals: [1.35, .44, .62] };
const MOTE = { // drift in m/s, size in m, number
  dust: [0.05, -0.02, 0.03, 0.012, 0], rain: [0.4, -11, 0, 0.012, 1], snow: [0.25, -0.75, 0.1, 0.026, 2], ash: [0.2, 0.25, 0, 0.018, 3], petals: [0.7, -0.6, 0.2, 0.055, 4], leaves: [0.9, -0.8, 0.3, 0.075, 5], sparks: [0.1, 0.8, 0, 0.016, 6], bubbles: [0, 0.45, 0, 0.03, 7],
};

// Integral of a smooth ramp. Gusts change velocity, never the position of drops already in flight.
function ramp(t, span) {
  if (t <= 0) return 0;
  if (t >= span) return t - span * .5;
  const u = t / span;
  return span * u * u * u * (1 - .5 * u);
}

export function weatherAt(scene, time, out) {
  const event = scene.atmosphere;
  const t = time - scene.t, duration = Math.max(1, scene.end - scene.t);
  const { heading, force, peak, intent, kind, shape } = event;
  const angle = heading * Math.PI / 180;
  const span = Math.min(4, duration * .22), since = t - peak * duration;
  const rise = (v) => { const u = Math.min(1, Math.max(0, v / span)); return u * u * (3 - 2 * u); };
  let power = .7, travel = .7 * t;
  if (intent === 'sweep') {
    power = rise(since + span) - rise(since);
    travel = ramp(since + span, span) - ramp(since, span);
  } else if (intent !== 'linger') {
    power = rise(since + span * .5);
    travel = ramp(since + span * .5, span);
    if (intent === 'reveal') { power = 1 - power; travel = t - travel; }
  }
  const scale = force * (kind === 'rain' ? 9 : kind === 'snow' ? 3.6 : 5.4);
  const speed = scale * (.14 + .86 * power), drift = scale * (.14 * t + .86 * travel);
  const x = Math.cos(angle), z = Math.sin(angle);
  out.wx = x * speed; out.wz = z * speed;
  out.dx = x * drift; out.dz = z * drift;
  out.strength = force * (.12 + .88 * power);
  out.streak = shape === 'mist' ? 4 : shape === 'sheets' ? 21 : 12;
  out.size = shape === 'mist' || shape === 'powder' ? .55 : shape === 'flakes' ? 1.5 : 1;
  out.shaft = shape === 'shafts' ? out.strength : 0;
  out.sun = kind === 'sun' ? .68 + out.strength * (shape === 'glint' ? .98 : .65) : kind === 'cloud' || kind === 'rain' ? 1.2 - out.strength * .65 : 1;
  out.cloud = kind === 'cloud' || kind === 'snow' || kind === 'rain' ? .45 + out.strength * .65 : 1;
  return out;
}

/** The light that the worker found for a shape, as one colour: what a model in its place is lit by. */
function mean(bytes) {
  const s = new Uint16Array(bytes.buffer, bytes.byteOffset, bytes.byteLength >> 1);
  const sum = [0, 0, 0];
  let n = 0;
  for (let o = 16; o < s.length; o += (3 * STRIDE) / 2, n++) for (let c = 0; c < 3; c++) sum[c] += (s[o + c] / 65535) ** 2 * 8; // of every third corner
  return sum.map((v) => v / n);
}

/** One scene on the graphics card. */
class Place {
  constructor(space, matters) {
    this.space = space;
    this.pieces = [];
    this.halos = 0;
    this.stood = new Map(); // id of a shape -> the model that stands in its place
    this.lit = 0; // how far its real light has come up
    this.done = false;
    this.pattern = new Float32Array(SURFACES.length);
    this.tiles = SURFACES.map((role) => {
      const url = matters?.[role]?.tile;
      if (!url || !/^\/(?:tiles\/|media\/tiles\/tile-)[a-z]{2,18}(?:-[a-z]{2,18}){0,4}\.webp$/.test(url)) return null;
      return space.acquire(url);
    });
  }

  /** The worker sends a shape and later its light. A model may take the shape's place; of the light it keeps the mean. */
  piece({ id, bytes, n, runs, box, lit, moves, back, model }) {
    const stood = this.stood.get(id);
    if (stood) {
      if (lit) stood.data.set([...mean(bytes), 1], 12);
      return;
    }
    const { gl } = this.space;
    let p = this.pieces[id];
    if (!p) {
      p = this.pieces[id] = { vao: gl.createVertexArray(), buffer: gl.createBuffer(), n, runs, box, moves, back };
      gl.bindVertexArray(p.vao);
      gl.bindBuffer(gl.ARRAY_BUFFER, p.buffer);
      gl.bufferData(gl.ARRAY_BUFFER, bytes, gl.STATIC_DRAW);
      gl.vertexAttribPointer(0, 3, gl.FLOAT, false, STRIDE, 0);
      gl.vertexAttribPointer(1, 4, gl.BYTE, true, STRIDE, 12);
      gl.vertexAttribPointer(2, 4, gl.UNSIGNED_BYTE, true, STRIDE, 16);
      gl.vertexAttribIPointer(3, 4, gl.UNSIGNED_BYTE, STRIDE, 20);
      gl.vertexAttribPointer(4, 2, gl.FLOAT, false, STRIDE, 24);
      gl.vertexAttribPointer(5, 4, gl.UNSIGNED_SHORT, true, STRIDE, 32);
      for (let k = 0; k < 6; k++) gl.enableVertexAttribArray(k);
      gl.bindVertexArray(null);
      if (moves) { // it needs room for its way
        const r = Math.max(box[3] - box[0], box[5] - box[2], /swinging|toppling/.test(moves.kind) ? (box[4] - box[1]) * 1.7 : 0) * 0.6 + 0.3;
        p.box = [moves.x - r, box[1] - 0.5, moves.z - r, moves.x + r, box[4] + 0.5, moves.z + r];
      }
      this.shadow = null;
    } else {
      gl.bindBuffer(gl.ARRAY_BUFFER, p.buffer);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, bytes);
    }
    p.lit = lit;
    p.takes ||= !!model;
    if (lit && p.takes) p.light = mean(bytes);
  }

  /** A model stands where the shape at `id` stood. Of the shape nothing is kept but its room and its light. False when one stands there already. */
  stand({ id, key, model, at, box, moves, back }) {
    if (this.stood.has(id)) return false;
    const { gl } = this.space;
    const p = this.pieces[id];
    const data = new Float32Array(16);
    data.set(at);
    if (p?.light) data.set([...p.light, 1], 12);
    this.stood.set(id, { prop: this.space.prop(key, model), data, box: (moves && p?.box) || box, moves, back });
    if (p) {
      gl.deleteVertexArray(p.vao);
      gl.deleteBuffer(p.buffer);
      delete this.pieces[id];
    }
    this.shadow = null;
    return true;
  }

  /** Lamps that shine through the air: [{x, y, z, r, color, glow}]. */
  shine(list) {
    const { gl } = this.space;
    this.halos = Math.min(HALOS, list.length);
    const data = new Float32Array(Math.max(1, this.halos) * 8);
    for (let k = 0; k < this.halos; k++) data.set([list[k].x, list[k].y, list[k].z, list[k].r, ...list[k].color, list[k].glow], k * 8);
    this.haloArray = gl.createVertexArray();
    this.haloBuffer = gl.createBuffer();
    gl.bindVertexArray(this.haloArray);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.haloBuffer);
    gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
    for (const k of [0, 1]) {
      gl.enableVertexAttribArray(k);
      gl.vertexAttribPointer(k, 4, gl.FLOAT, false, 32, k * 16);
      gl.vertexAttribDivisor(k, 1);
    }
    gl.bindVertexArray(null);
  }

  /** The picture that the sun has of it: made once, when all of it is there. */
  shade(w) {
    const { gl, programs, shadowFrame, shadows } = this.space;
    if (this.shadow) return;
    this.shadow = this.texture ??= shadows.pop() ?? this.space.shadowTexture();
    const b = [Infinity, Infinity, Infinity, -Infinity, -Infinity, -Infinity];
    const widen = (box) => box.forEach((v, c) => (b[c] = c < 3 ? Math.min(b[c], v) : Math.max(b[c], v)));
    this.pieces.forEach((p, k) => k && !p.back && widen(p.box));
    for (const s of this.stood.values()) if (!s.back) widen(s.box);
    if (b[0] > b[3]) b.splice(0, 6, -1, 0, -1, 1, 1, 1);
    const L = w.sun.map((v) => -v);
    const l = Math.hypot(L[0], L[2]) || 1e-6;
    const R = [-L[2] / l, 0, L[0] / l];
    const U = [(-L[0] * L[1]) / l, l, (-L[2] * L[1]) / l];
    const m = (this.sunView ??= new Float32Array(16));
    const [lo, hi] = [[1e9, 1e9, 1e9], [-1e9, -1e9, -1e9]];
    for (let k = 0; k < 8; k++) {
      const p = [b[k & 1 ? 3 : 0], b[k & 2 ? 4 : 1], b[k & 4 ? 5 : 2]];
      [R, U, L].forEach((a, c) => {
        const d = a[0] * p[0] + a[1] * p[1] + a[2] * p[2];
        [lo[c], hi[c]] = [Math.min(lo[c], d), Math.max(hi[c], d)];
      });
    }
    const half = lo.map((v, c) => Math.min(c < 2 ? 46 : 200, (hi[c] - v) / 2 + 1)); // what is farther out has no shadow worth its points
    for (let c = 0; c < 3; c++) m.set([R[c] / half[0], U[c] / half[1], L[c] / half[2], 0], c * 4);
    m.set([...[0, 1, 2].map((c) => -(lo[c] + hi[c]) / 2 / half[c]), 1], 12);
    gl.bindFramebuffer(gl.FRAMEBUFFER, shadowFrame);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, this.shadow, 0);
    gl.viewport(0, 0, SHADE, SHADE);
    gl.depthMask(true);
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LESS);
    gl.disable(gl.BLEND);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.useProgram(programs.shadow.program);
    gl.uniformMatrix4fv(programs.shadow.at.uView, false, m);
    this.pieces.forEach((p, k) => {
      if (!p || !k || p.moves || p.back) return; // the ground shades nothing, what is behind everything would take the sun from all, and what moves would leave its shadow behind
      gl.bindVertexArray(p.vao);
      gl.drawArrays(gl.TRIANGLES, 0, p.n);
    });
    gl.useProgram(programs.cast.program);
    gl.uniformMatrix4fv(programs.cast.at.uView, false, m);
    this.space.stamp([...this.stood.values()].filter((s) => !s.moves && !s.back));
    gl.bindVertexArray(null);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  dispose() {
    this.disposed = true;
    const { gl, shadows } = this.space;
    for (const tile of this.tiles) if (tile && !--tile.users) {
      this.space.tiles.delete(tile.url);
      tile.abort.abort();
      tile.bitmap?.close();
      if (tile.texture) gl.deleteTexture(tile.texture);
    }
    for (const p of this.pieces) if (p) {
      gl.deleteVertexArray(p.vao);
      gl.deleteBuffer(p.buffer);
    }
    for (const s of this.stood.values()) this.space.drop(s.prop);
    if (this.haloArray) gl.deleteVertexArray(this.haloArray);
    if (this.haloBuffer) gl.deleteBuffer(this.haloBuffer);
    if (this.texture) shadows.push(this.texture);
  }
}

/** The surfaces as single bytes; null when they cannot be had, and then the space is as good as it was without them. */
let read = null;
export function skins() {
  return (read ??= (async () => {
    const r = await fetch('matter.webp');
    if (!r.ok) return null;
    const picture = await createImageBitmap(await r.blob());
    const c = new OffscreenCanvas(SKIN, SKIN).getContext('2d', { willReadFrequently: true });
    const out = new Uint8Array(SKIN * SKIN * SKINS.length);
    for (let n = 0; n < SKINS.length; n++) {
      c.drawImage(picture, 0, -n * SKIN);
      const { data } = c.getImageData(0, 0, SKIN, SKIN);
      for (let i = 0, o = n * SKIN * SKIN; i < SKIN * SKIN; i++) out[o + i] = data[i * 4];
      await new Promise((r) => setTimeout(r)); // between two of them the page goes on
    }
    picture.close();
    return out;
  })().catch(() => null));
}

export class Space {
  constructor(canvas) {
    this.canvas = canvas;
    this.gl = canvas.getContext('webgl2', { alpha: false, antialias: true, depth: true, stencil: true, powerPreference: 'high-performance' });
    if (!this.gl) return;
    this.scale = 1; // of the points that are drawn, 0.5..1
    this.lamps = new Float32Array(8);
    this.lampColors = new Float32Array(6);
    this.none = new Float32Array(8);
    this.words = new Float32Array([4, 2]); // half the width and height of the line that is sung, m
    this.sung = new Float32Array(4);
    this.sungIs = new Float32Array([4, 2, 0.06, 1]);
    this.afar = [new Float32Array(4), new Float32Array(4)]; // the same for a scene that lies behind the one in which it is sung
    this.modelKeys = new Set();
    this.shadows = []; // textures that nobody uses
    this.build();
  }

  // ---------------------------------------------------------------- once

  build() {
    const { gl } = this;
    this.parallel = gl.getExtension('KHR_parallel_shader_compile');
    this.sharp = gl.getExtension('EXT_texture_filter_anisotropic');
    if (this.sharp) this.anisotropy = Math.min(4, gl.getParameter(this.sharp.MAX_TEXTURE_MAX_ANISOTROPY_EXT));
    this.programs = Object.fromEntries(Object.entries({ world: [WORLD_VERT, WORLD_FRAG()], shadow: [SHADOW_VERT, SHADOW_FRAG], sky: [SKY_VERT, SKY_FRAG], halo: [HALO_VERT, HALO_FRAG], mote: [MOTE_VERT, MOTE_FRAG], card: [CARD_VERT, CARD_FRAG], pane: [PANE_VERT, PANE_FRAG], focus: [FOCUS_VERT, FOCUS_FRAG],
      scenery: [FOCUS_VERT, SCENERY], shoal: [SHOAL_VERT, SHOAL_FRAG], prop: [PROP_VERT, PROP_FRAG], cast: [CAST_VERT, SHADOW_FRAG], ...Object.fromEntries(Array.from({ length: GROUPS }, (_, g) => [`matter${g}`, [WORLD_VERT, WORLD_FRAG(g)]])) }).map(([name, [v, f]]) => {
      const program = gl.createProgram();
      for (const [type, text] of [[gl.VERTEX_SHADER, v], [gl.FRAGMENT_SHADER, f]]) {
        const s = gl.createShader(type);
        gl.shaderSource(s, text);
        gl.compileShader(s);
        gl.attachShader(program, s);
      }
      gl.linkProgram(program);
      return [name, { program, at: null }];
    }));
    this.matters = Array.from({ length: GROUPS }, (_, g) => this.programs[`matter${g}`]);
    const texture = (unit, kindOf, params) => {
      const t = gl.createTexture();
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.bindTexture(kindOf, t);
      for (const [k, v] of params) gl.texParameteri(kindOf, k, v);
      return t;
    };
    const edge = [[gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]];
    this.shadowTexture = () => {
      const t = texture(SHADOW, gl.TEXTURE_2D, [...edge, [gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE], [gl.TEXTURE_COMPARE_FUNC, gl.LEQUAL]]);
      gl.texStorage2D(gl.TEXTURE_2D, 1, gl.DEPTH_COMPONENT16, SHADE, SHADE);
      return t;
    };
    this.shadows = [0, 1, 2].map(() => this.shadowTexture()); // so many scenes can be near at once
    this.shadowFrame = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.shadowFrame);
    gl.drawBuffers([gl.NONE]);
    gl.readBuffer(gl.NONE);
    this.grain = texture(7, gl.TEXTURE_2D, [[gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR]]);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, 128, 128, 0, gl.RGBA, gl.UNSIGNED_BYTE, noise());
    gl.generateMipmap(gl.TEXTURE_2D);
    this.skins = texture(MATTER, gl.TEXTURE_2D_ARRAY, [[gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR]]);
    gl.texImage3D(gl.TEXTURE_2D_ARRAY, 0, gl.R8, 4, 4, SKINS.length, 0, gl.RED, gl.UNSIGNED_BYTE, new Uint8Array(16 * SKINS.length).fill(128));
    gl.generateMipmap(gl.TEXTURE_2D_ARRAY);
    this.worn = 0; // until they are there every matter looks as it does without them
    skins().then((bytes) => bytes && (this.fresh = bytes));
    this.tiles = new Map();
    this.painting = Promise.resolve();
    this.focusImage = null;
    this.mirrorFrame = gl.createFramebuffer();
    this.mirrorDepth = gl.createRenderbuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    this.empty = gl.createVertexArray();
    this.props = new Map(); // key of a model -> it on the card, once for all scenes
    this.crowd = new Float32Array(16 * 32); // the places where the one that is drawn stands
    this.crowdBuffer = gl.createBuffer();
    this.white = this.picture(null, gl.RGBA8);
  }

  /** All programs are there; they are made beside the page, and nothing waits for them. */
  ready() {
    const { gl } = this;
    for (const p of Object.values(this.programs)) {
      if (p.at) continue;
      if (this.parallel && !gl.getProgramParameter(p.program, this.parallel.COMPLETION_STATUS_KHR)) {
        if (this.matters.includes(p)) continue; // until they are there the one for all matter does their work
        return false;
      }
      if (!gl.getProgramParameter(p.program, gl.LINK_STATUS)) throw new Error(`space: ${gl.getProgramInfoLog(p.program)} ${gl.getAttachedShaders(p.program).map((s) => gl.getShaderInfoLog(s)).join(' ')}`);
      p.at = {};
      for (let k = gl.getProgramParameter(p.program, gl.ACTIVE_UNIFORMS) - 1; k >= 0; k--) {
        const name = gl.getActiveUniform(p.program, k).name.replace('[0]', '');
        p.at[name] = gl.getUniformLocation(p.program, name);
      }
      gl.useProgram(p.program);
      for (const [name, unit] of [['uNoise', 7], ['uShadow', SHADOW], ['uMirror', MIRROR], ['uPicture', HERS], ['uMatter', MATTER], ['uBase', BASE], ['uOrm', ORM], ['uEmit', GLOW]]) if (p.at[name]) gl.uniform1i(p.at[name], unit);
      if (p.at.uScene) gl.uniform1i(p.at.uScene, FOCUS);
      if (p.at.uTile) gl.uniform1iv(p.at.uTile, SURFACES.map((_, i) => TILE + i));
    }
    return true;
  }

  /** Brings the surfaces to the card, before the first picture or between two scenes. */
  dress() {
    const { gl, fresh } = this;
    if (!fresh || gl.isContextLost()) return;
    this.fresh = null;
    gl.activeTexture(gl.TEXTURE0 + MATTER);
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, this.skins);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.texImage3D(gl.TEXTURE_2D_ARRAY, 0, gl.R8, SKIN, SKIN, SKINS.length, 0, gl.RED, gl.UNSIGNED_BYTE, fresh);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
    gl.generateMipmap(gl.TEXTURE_2D_ARRAY);
    if (this.sharp) gl.texParameteri(gl.TEXTURE_2D_ARRAY, this.sharp.TEXTURE_MAX_ANISOTROPY_EXT, this.anisotropy);
    this.worn = 1;
  }

  size(w, h, dpr) {
    const { gl, canvas } = this;
    Object.assign(this, { w, h });
    const [W, H] = [Math.round(w * dpr), Math.round(h * dpr)];
    if (this.focusImage && canvas.width === W && canvas.height === H) return;
    Object.assign(canvas, { width: W, height: H });
    if (this.focusImage) gl.deleteTexture(this.focusImage);
    this.focusImage = gl.createTexture();
    gl.activeTexture(gl.TEXTURE0 + FOCUS);
    gl.bindTexture(gl.TEXTURE_2D, this.focusImage);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGB8, W, H); // the stage framebuffer has no alpha channel
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    this.mw = Math.round(w * 0.6);
    this.mh = Math.round(h * 0.6);
    gl.deleteTexture(this.mirror);
    this.mirror = gl.createTexture();
    gl.activeTexture(gl.TEXTURE0 + MIRROR);
    gl.bindTexture(gl.TEXTURE_2D, this.mirror);
    for (const [k, v] of [[gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE], [gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
    gl.texStorage2D(gl.TEXTURE_2D, 5, gl.RGBA8, this.mw, this.mh);
    gl.bindRenderbuffer(gl.RENDERBUFFER, this.mirrorDepth);
    gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT16, this.mw, this.mh);
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.mirrorFrame);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.mirror, 0);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, this.mirrorDepth);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  /** The weather and the light of the place: colours as "#rrggbb". */
  weather({ top, low, sun, strong, from, fill, haze, stars = 0, clouds = 0, disc = 0, air = 'dust', tint, wet = 0, bright = 1 }) {
    const l = Math.hypot(...from);
    return { top: linear(top), low: linear(low), sunny: linear(sun).map((v) => v * strong * 2.6), sun: from.map((v) => v / l), fill, haze, heaven: [stars, clouds, disc, 0.045], air, tint: linear(tint ?? sun), wet, bright };
  }

  scene(matters) {
    return new Place(this, matters);
  }

  /** Neighbouring scenes share one download and one GPU copy. No image holds up a scene. */
  acquire(url) {
    let tile = this.tiles.get(url);
    if (!tile) {
      tile = { url, users: 0, abort: new AbortController() };
      this.tiles.set(url, tile);
      const load = async () => {
        if (!tile.users) return;
        try {
          const response = await fetch(url, { signal: tile.abort.signal, priority: 'low' });
          if (!response.ok) throw new Error(`HTTP ${response.status}`);
          const image = await createImageBitmap(await response.blob());
          if (tile.users && image.width === image.height && image.width <= 1024) tile.bitmap = image;
          else image.close();
        } catch (error) {
          if (!tile.abort.signal.aborted) console.warn('stage texture', url, error.message);
        }
      };
      // A painting may take a while. Never occupy all the phone's connections waiting for pictures.
      if (url.startsWith('/media/')) this.painting = this.painting.then(load);
      else queueMicrotask(load);
    }
    tile.users++;
    return tile;
  }

  /** At most one decoded image per frame. Keep the original shading until its pattern fades in. */
  uploadTile() {
    const { gl } = this;
    if (this.fresh) return this.dress();
    for (const tile of this.tiles.values()) if (tile.bitmap) {
      gl.activeTexture(gl.TEXTURE0 + TILE);
      gl.bindTexture(gl.TEXTURE_2D, tile.texture = gl.createTexture());
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, tile.bitmap);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
      gl.generateMipmap(gl.TEXTURE_2D);
      if (this.sharp) gl.texParameteri(gl.TEXTURE_2D, this.sharp.TEXTURE_MAX_ANISOTROPY_EXT, this.anisotropy);
      tile.bitmap.close();
      tile.bitmap = null;
      tile.since = performance.now();
      break;
    }
  }

  // ---------------------------------------------------------------- every frame

  /** The matrices of a layer: the camera {eye, look, up} in the measure of its scene, between `near` and `far`. */
  aim(layer) {
    const { eye, look, up } = layer.cam;
    const { tx, ty, shift = 0 } = this.lens;
    const r = [look[1] * up[2] - look[2] * up[1], look[2] * up[0] - look[0] * up[2], look[0] * up[1] - look[1] * up[0]];
    layer.right = r;
    const m = (layer.view ??= new Float32Array(16));
    const [n, f] = [layer.near, layer.far];
    const dot = (a) => -(a[0] * eye[0] + a[1] * eye[1] + a[2] * eye[2]);
    const [a, b] = [(f + n) / (f - n), (-2 * f * n) / (f - n)];
    for (let c = 0; c < 3; c++) m.set([r[c] / tx, up[c] / ty + shift * look[c], look[c] * a, look[c]], c * 4);
    m.set([dot(r) / tx, dot(up) / ty + shift * dot(look), dot(look) * a + b, dot(look)], 12);
    const b0 = (layer.back ??= new Float32Array(16)); // from a point of the picture to a point before the lens: exact, however near the nearest and far the farthest thing is
    for (let c = 0; c < 3; c++) [b0[c], b0[4 + c], b0[12 + c]] = [r[c] * tx, up[c] * ty, eye[c] + look[c] - up[c] * ty * shift];
    b0[15] = 1;
    layer.flipped ??= new Float32Array(16); // the same seen in a floor at height 0: the place upside down
    layer.flipped.set(m);
    for (let k = 4; k < 8; k++) layer.flipped[k] = -m[k];
    // the planes between which something can be seen
    layer.sides = [0, 1].flatMap((c) => [1, -1].map((s) => [m[3] + s * m[c], m[7] + s * m[4 + c], m[11] + s * m[8 + c], m[15] + s * m[12 + c]])).concat([[m[3], m[7], m[11], m[15]]]);
  }

  inSight(layer, b, flip = false) {
    for (const [x, y, z, w] of layer.sides) {
      const [lo, hi] = flip ? [-b[4], -b[1]] : [b[1], b[4]];
      if ((x > 0 ? b[3] : b[0]) * x + (y > 0 ? hi : lo) * y + (z > 0 ? b[5] : b[2]) * z + w < 0) return false;
    }
    return true;
  }

  use(name, layer, flip = false) {
    const { gl } = this;
    const p = this.programs[name];
    gl.useProgram(p.program);
    const { at } = p;
    const w = layer.weather;
    const { eye } = layer.cam;
    if (at.uEye) gl.uniform3f(at.uEye, eye[0], flip ? -eye[1] : eye[1], eye[2]);
    if (at.uTop) gl.uniform3fv(at.uTop, w.top);
    if (at.uLow) gl.uniform3fv(at.uLow, w.low);
    if (at.uSun) gl.uniform3fv(at.uSun, w.sun);
    const gust = layer.gust;
    if (at.uWind) gl.uniform2f(at.uWind, gust?.wx ?? 0, gust?.wz ?? 0);
    if (at.uDrift) gl.uniform2f(at.uDrift, gust?.dx ?? 0, gust?.dz ?? 0);
    if (at.uSunny) {
      const gain = gust?.sun ?? 1;
      gl.uniform3f(at.uSunny, w.sunny[0] * gain, w.sunny[1] * gain, w.sunny[2] * gain);
    }
    if (at.uFill) gl.uniform3fv(at.uFill, w.fill);
    if (at.uZenith) gl.uniform3fv(at.uZenith, layer.zenith ?? ABOVE);
    if (at.uTime) gl.uniform1f(at.uTime, this.time % 3600);
    if (at.uAir) gl.uniform1f(at.uAir, w.haze);
    if (at.uStart) gl.uniform1f(at.uStart, layer.start);
    if (at.uHush) gl.uniform1f(at.uHush, w.bright);
    if (at.uPulse) gl.uniform1f(at.uPulse, this.pulse);
    if (at.uSung) {
      const [sung, is] = flip ? [NOBODY, this.sungIs] : layer.lamps ? [this.sung, this.sungIs] : this.beyond(layer);
      gl.uniform4fv(at.uSung, sung);
      gl.uniform4fv(at.uSungIs, is);
    }
    return at;
  }

  /** Follows the lamp of the line that is sung: from one line to the next what stands back does not leap, and it does not come and go between two words. */
  rest(layer, time) {
    const { sung, sungIs, lamps, words } = this;
    const place = layer?.place;
    const dt = time - this.rested;
    this.rested = time;
    this.singing = layer;
    const held = layer?.held; // of a group: the line that goes with the lens, or null when there is none
    const on = !!layer && (held === undefined ? lamps[7] > 0.03 : !!held?.sung); // just before an opening is passed only what lies behind it is drawn, and no line of this scene
    const anew = !(dt >= 0 && dt < 0.5) || place !== this.restedIn;
    this.restedIn = place;
    if (on) {
      const k = anew || sung[3] < 0.02 ? 1 : 1 - Math.exp(-9 * dt);
      if (!held) {
        for (let i = 0; i < 3; i++) sung[i] += (lamps[4 + i] - sung[i]) * k;
        for (let i = 0; i < 2; i++) sungIs[i] += (words[i] - sungIs[i]) * k;
      }
      sungIs[2] = layer.scene.behind ?? 0.09;
    }
    sungIs[3] = held?.metre ?? 1;
    if (held) {
      sung.set(held.at);
      sungIs.set(held.half);
    }
    sung[3] = held === null ? 0 : anew ? +on : Math.max(0, Math.min(1, sung[3] + (on ? dt / 0.35 : -dt / (held ? 0.3 : 1.1))));
  }

  /** The line that is sung as a scene behind it has it: in the same direction, as large to the eye, and before everything, for that scene has another measure. */
  beyond(layer) {
    const { sung, singing: main } = this;
    if (!(sung[3] > 0) || !main || layer.over || !layer.right) return [NOBODY, this.sungIs];
    const [a, b] = [main.cam, layer.cam];
    const d = [0, 1, 2].map((c) => sung[c] - a.eye[c]);
    if (layer.pane && Math.hypot(...[0, 1, 2].map((c) => layer.pane.at[c] - (layer.of ?? main).cam.eye[c])) < Math.hypot(...d)) return [NOBODY, this.sungIs]; // the opening is before the line
    const dot = (u, v) => u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    const [x, y, z] = [dot(d, main.right), dot(d, a.up), dot(d, a.look)];
    const [to, is] = this.afar;
    for (let c = 0; c < 3; c++) to[c] = b.eye[c] + (layer.right[c] * x + b.up[c] * y + b.look[c] * z) * TINY;
    to[3] = sung[3];
    is.set([this.sungIs[0] * TINY, this.sungIs[1] * TINY, this.sungIs[2], TINY]);
    return this.afar;
  }

  /** The matter of one scene, into whatever is bound. */
  world(layer, flip, rich) {
    const { gl, time, pulse } = this;
    const { place, weather: w } = layer;
    const view = flip ? layer.flipped : layer.view;
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    const now = performance.now();
    for (let i = 0; i < place.tiles.length; i++) {
      const tile = place.tiles[i];
      gl.activeTexture(gl.TEXTURE0 + TILE + i);
      gl.bindTexture(gl.TEXTURE_2D, tile?.texture ?? this.grain);
      const fade = !flip && tile?.texture ? Math.min(1, (now - tile.since) / 650) : 0;
      place.pattern[i] = this.detail * fade * fade * (3 - 2 * fade);
    }
    gl.activeTexture(gl.TEXTURE0 + SHADOW);
    gl.bindTexture(gl.TEXTURE_2D, place.shadow);
    const parted = !flip && !layer.cut && this.matters.every((p) => p.at);
    const seen = place.pieces.filter((p, id) => p && !(flip && id === 0) && this.inSight(layer, p.box, flip));
    for (let g = 0; g < (parted ? GROUPS : 1); g++) {
      if (parted && !seen.some((p) => p.runs[g])) continue;
      const at = this.use(parted ? `matter${g}` : 'world', layer, flip);
      gl.uniformMatrix4fv(at.uView, false, view);
      gl.uniformMatrix4fv(at.uShade, false, place.sunView);
      gl.uniform2f(at.uSize, flip ? this.mw : this.dw, flip ? this.mh : this.dh);
      if (!parted) gl.uniform4fv(at.uCut, flip ? [0, 1, 0, 0.02] : layer.cut ?? NOWHERE);
      gl.uniform1f(at.uWet, w.wet);
      gl.uniform1f(at.uRich, rich);
      gl.uniform1f(at.uWorn, flip ? 0 : this.worn * Math.min(1, rich * 1.5)); // a phone that gets too warm does without
      if (at.uReef) gl.uniform1f(at.uReef, layer.scene.place === 'reef' ? .35 + .65 * rich : 0);
      gl.uniform1f(at.uLit, place.lit);
      gl.uniform1f(at.uVeil, layer.veil ?? 0);
      gl.uniform1f(at.uBeam, flip ? 0 : layer.beam ?? 0);
      gl.uniform4fv(at.uPattern, place.pattern);
      gl.uniform4fv(at.uLamp, layer.lamps ? this.lamps : this.none);
      gl.uniform3fv(at.uLampC, this.lampColors);
      gl.uniform1f(at.uPresence, layer.card && !flip ? 1 - layer.card.clear : 0);
      if (layer.card && !flip) gl.uniform4fv(at.uCaster, layer.card.shade);
      let still = false;
      for (const p of seen) {
        const n = parted ? p.runs[g] : p.n;
        if (!n) continue;
        if (p.moves) {
          gl.uniformMatrix4fv(at.uMove, false, moved(p.moves, time, pulse, this.motion ??= new Float32Array(16)));
          still = false;
        } else if (!still) {
          gl.uniformMatrix4fv(at.uMove, false, STILL);
          still = true;
        }
        gl.bindVertexArray(p.vao);
        gl.drawArrays(gl.TRIANGLES, parted ? p.runs.slice(0, g).reduce((a, k) => a + k, 0) : 0, n);
        if (!flip) this.drawn += n;
      }
    }
    this.furniture(layer, flip, rich);
    for (const p of place.pictures ?? []) {
      const c = this.use('card', layer, flip);
      gl.uniformMatrix4fv(c.uView, false, view);
      gl.uniform3fv(c.uAt, p.at);
      gl.uniform3fv(c.uX, p.x);
      gl.uniform3fv(c.uY, p.y);
      gl.uniform4f(c.uPart, 0, 0, 1, 1);
      gl.uniform4f(c.uLit, 0.9, 0.9, 0.9, 1);
      gl.uniform1f(c.uKind, 1);
      gl.uniform4fv(c.uCut, flip ? [0, 1, 0, 0] : layer.cut ?? NOWHERE);
      gl.uniform1i(c.uPicture, PAINTED);
      gl.activeTexture(gl.TEXTURE0 + PAINTED);
      gl.bindTexture(gl.TEXTURE_2D, p.texture);
      gl.bindVertexArray(this.empty);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }
    gl.bindVertexArray(null);
  }

  picture(image, format) {
    const { gl } = this;
    gl.activeTexture(gl.TEXTURE0 + BASE);
    const t = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, t);
    if (image) gl.texImage2D(gl.TEXTURE_2D, 0, format, gl.RGBA, gl.UNSIGNED_BYTE, image);
    else gl.texImage2D(gl.TEXTURE_2D, 0, format, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(4).fill(255));
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    if (image && this.sharp) gl.texParameteri(gl.TEXTURE_2D, this.sharp.TEXTURE_MAX_ANISOTROPY_EXT, this.anisotropy);
    return t;
  }

  /** A model on the card, shared by all scenes in which one stands. `model`: {parts: [{corners, indices, base, orm, glow, color, light, metal, rough, clear}]}. */
  prop(key, model) {
    const { gl } = this;
    let prop = this.props.get(key);
    if (!prop) {
      const parts = model.parts.map(({ corners, indices, base, orm, glow, color, light, metal, rough, clear }) => {
        const part = {
          vao: gl.createVertexArray(), buffers: [gl.createBuffer(), gl.createBuffer()], count: indices.length, type: indices instanceof Uint16Array ? gl.UNSIGNED_SHORT : gl.UNSIGNED_INT,
          textures: [base && this.picture(base, gl.SRGB8_ALPHA8), orm && this.picture(orm, gl.RGBA8), glow && this.picture(glow, gl.SRGB8_ALPHA8)],
          color, light, stuff: [metal, rough, clear],
        };
        gl.bindVertexArray(part.vao);
        gl.bindBuffer(gl.ARRAY_BUFFER, part.buffers[0]);
        gl.bufferData(gl.ARRAY_BUFFER, corners, gl.STATIC_DRAW);
        for (const [k, size, from] of [[0, 3, 0], [1, 3, 12], [2, 2, 24]]) gl.vertexAttribPointer(k, size, gl.FLOAT, false, 32, from);
        gl.bindBuffer(gl.ARRAY_BUFFER, this.crowdBuffer);
        for (let k = 0; k < 4; k++) {
          gl.vertexAttribPointer(3 + k, 4, gl.FLOAT, false, 64, k * 16);
          gl.vertexAttribDivisor(3 + k, 1);
        }
        for (let k = 0; k < 7; k++) gl.enableVertexAttribArray(k);
        gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, part.buffers[1]);
        gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, indices, gl.STATIC_DRAW);
        gl.bindVertexArray(null);
        return part;
      });
      this.props.set(key, (prop = { key, parts, users: 0 }));
    }
    prop.users++;
    return prop;
  }

  drop(prop) {
    const { gl } = this;
    if (--prop.users) return;
    for (const { vao, buffers, textures } of prop.parts) {
      gl.deleteVertexArray(vao);
      for (const b of buffers) gl.deleteBuffer(b);
      for (const t of textures) if (t) gl.deleteTexture(t);
    }
    if (this.props.get(prop.key) === prop) this.props.delete(prop.key);
  }

  /** Draws with the program in use: each model once for all places of `list` where it stands. `at`: where its material goes, unless only its shape counts. */
  stamp(list, at) {
    const { gl } = this;
    const kinds = new Map();
    for (const s of list) kinds.get(s.prop)?.push(s) ?? kinds.set(s.prop, [s]);
    for (const [prop, all] of kinds) {
      if (this.crowd.length < all.length * 16) this.crowd = new Float32Array(all.length * 32);
      for (const [k, s] of all.entries()) this.crowd.set(s.data, k * 16);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.crowdBuffer);
      gl.bufferData(gl.ARRAY_BUFFER, this.crowd, gl.STREAM_DRAW, 0, all.length * 16);
      for (const part of prop.parts) {
        if (at) {
          for (const [k, t] of part.textures.entries()) {
            gl.activeTexture(gl.TEXTURE0 + BASE + k);
            gl.bindTexture(gl.TEXTURE_2D, t || this.white);
          }
          gl.uniform3fv(at.uColor, part.color);
          gl.uniform3fv(at.uGlow, part.light);
          gl.uniform3fv(at.uStuff, part.stuff);
        }
        gl.bindVertexArray(part.vao);
        gl.drawElementsInstanced(gl.TRIANGLES, part.count, part.type, 0, all.length);
      }
    }
  }

  /** The models of a scene: those that stand still all at once, what moves one by one. */
  furniture(layer, flip, rich) {
    const { gl, time, pulse } = this;
    const { place, weather: w } = layer;
    if (!place.stood.size) return;
    const seen = [...place.stood.values()].filter((s) => this.inSight(layer, s.box, flip));
    if (!seen.length) return;
    const at = this.use('prop', layer, flip);
    gl.uniformMatrix4fv(at.uView, false, flip ? layer.flipped : layer.view);
    gl.uniformMatrix4fv(at.uShade, false, place.sunView);
    gl.uniform2f(at.uSize, flip ? this.mw : this.dw, flip ? this.mh : this.dh);
    gl.uniform4fv(at.uCut, flip ? [0, 1, 0, 0.02] : layer.cut ?? NOWHERE);
    gl.uniform1f(at.uRich, rich);
    gl.uniform1f(at.uLit, place.lit);
    gl.uniform1f(at.uVeil, layer.veil ?? 0);
    gl.uniform4fv(at.uLamp, layer.lamps ? this.lamps : this.none);
    gl.uniform3fv(at.uLampC, this.lampColors);
    gl.uniformMatrix4fv(at.uMove, false, STILL);
    this.stamp(seen.filter((s) => !s.moves), at);
    for (const s of seen) if (s.moves) {
      gl.uniformMatrix4fv(at.uMove, false, moved(s.moves, time, pulse, this.motion ??= new Float32Array(16)));
      this.stamp([s], at);
    }
    if (flip) return;
    for (const s of seen) {
      this.modelKeys.add(s.prop.key);
      for (const part of s.prop.parts) this.drawn += part.count;
    }
  }

  heaven(layer, flip) {
    const { gl } = this;
    const by = layer.under ?? layer; // the scene that this is around: from now on its own sky is above it
    const weather = layer.heaven ?? layer.weather;
    const s = this.use('sky', { ...by, weather });
    gl.uniformMatrix4fv(s.uBack, false, by.back);
    gl.uniform4f(s.uHeaven, weather.heaven[0], weather.heaven[1] * (by.gust?.cloud ?? 1), weather.heaven[2], weather.heaven[3]);
    gl.uniform1f(s.uShaft, flip ? 0 : by.gust?.shaft ?? 0);
    gl.uniform2f(s.uSize, flip ? this.mw : this.dw, flip ? this.mh : this.dh);
    gl.uniform1f(s.uLift, flip ? 1 : 0);
    gl.bindVertexArray(this.empty);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.bindVertexArray(null);
  }

  /** What shines through the air, over the matter. */
  glow(layer, view, flip) {
    const { gl } = this;
    gl.depthMask(false);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    if (!layer.place.halos) return;
    const c = this.use('halo', layer, flip);
    gl.uniformMatrix4fv(c.uView, false, view);
    gl.uniform3fv(c.uRight, layer.right);
    gl.uniform3fv(c.uUp, layer.cam.up);
    gl.bindVertexArray(layer.place.haloArray);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, layer.place.halos);
    gl.bindVertexArray(null);
  }

  /** Velody in the light of this place; `clear`: without the air before her. */
  card(layer, view, { texture, at, x, y, lit, side, part, clear }, flip) {
    const { gl } = this;
    const c = this.use('card', layer, flip);
    gl.uniform1f(c.uAir, layer.weather.haze * (1 - clear));
    gl.uniformMatrix4fv(c.uView, false, view);
    gl.uniform3fv(c.uAt, at);
    gl.uniform3fv(c.uX, x);
    gl.uniform3fv(c.uY, y);
    gl.uniform4fv(c.uPart, part);
    gl.uniform4f(c.uLit, ...lit, 1);
    gl.uniform2fv(c.uSide, side);
    gl.uniform1f(c.uKind, 0);
    gl.uniform1f(c.uFlat, flip ? 0 : layer.flat ?? 0);
    gl.uniform4fv(c.uCut, flip ? [0, 1, 0, 0] : layer.pane ? layer.cut : NOWHERE);
    gl.uniform1i(c.uPicture, HERS);
    gl.activeTexture(gl.TEXTURE0 + HERS);
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.bindVertexArray(this.empty);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    gl.bindVertexArray(null);
  }

  /** What one of a group keeps from the ground, before any of them is drawn: `fall`, patches that lie on it, see Troupe.lay(). */
  shadow(layer, view, { texture, part, fall }) {
    const { gl } = this;
    const c = this.use('card', layer);
    gl.uniformMatrix4fv(c.uView, false, view);
    gl.uniform4fv(c.uPart, part);
    gl.uniform1f(c.uKind, 0);
    gl.uniform4fv(c.uCut, NOWHERE);
    gl.uniform1i(c.uPicture, HERS);
    gl.activeTexture(gl.TEXTURE0 + HERS);
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.bindVertexArray(this.empty);
    for (const { at, x, y, dark, soft } of fall) {
      if (dark < 0.02) continue;
      gl.uniform3fv(c.uAt, at);
      gl.uniform3fv(c.uX, x);
      gl.uniform3fv(c.uY, y);
      gl.uniform2f(c.uShade, dark, soft);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }
    gl.uniform2f(c.uShade, 0, 0); // every other card is a picture
    gl.bindVertexArray(null);
  }

  motes(layer, many) {
    const { gl } = this;
    const w = layer.weather;
    const m = MOTE[w.air];
    if (!m || many < 0.02) return;
    const c = this.use('mote', layer);
    gl.uniformMatrix4fv(c.uView, false, layer.view);
    gl.uniform3fv(c.uRight, layer.right);
    gl.uniform3fv(c.uUp, layer.cam.up);
    const g = layer.gust;
    const t = this.time % 3600;
    gl.uniform4f(c.uFlow, g?.wx ?? m[0], m[1], g?.wz ?? m[2], m[3] * (w.air === 'bubbles' ? 2.6 : g?.size ?? 1));
    gl.uniform4f(c.uWeather, g?.dx ?? m[0] * t, g?.dz ?? m[2] * t, g?.streak ?? 13, g ? .24 + .76 * g.strength : 1);
    gl.uniform1f(c.uKind, m[4]);
    gl.uniform1f(c.uPixel, 0.8 / this.dh);
    const glow = m[4] === 6 ? 3 : 0;
    const tint = TINT[w.air];
    gl.uniform3fv(c.uTint, w.tint.map((v, k) => tint ? .76 * tint[k] + .24 * w.low[k] : v * (0.5 + glow) + w.low[k] * 0.5 + 0.02));
    gl.bindVertexArray(this.empty);
    const count = MOTES * many * (g ? .65 + g.strength * (g.streak === 21 ? 3 : 1.45) : 1);
    gl.uniform1f(c.uCount, count);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, Math.ceil(count));
    gl.bindVertexArray(null);
  }

  /** Gives the points of an opening free, and everything after it is drawn only there, until `close`. */
  open(layer, pane) {
    const { gl } = this;
    this.pane(layer, pane);
    gl.enable(gl.STENCIL_TEST);
    gl.stencilMask(255);
    gl.clear(gl.STENCIL_BUFFER_BIT);
    gl.colorMask(false, false, false, false);
    gl.enable(gl.DEPTH_TEST);
    gl.depthMask(false);
    gl.depthFunc(gl.LEQUAL);
    gl.stencilFunc(gl.ALWAYS, 1, 255);
    gl.stencilOp(gl.KEEP, gl.KEEP, gl.REPLACE);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    gl.stencilFunc(gl.EQUAL, 1, 255);
    gl.stencilOp(gl.KEEP, gl.KEEP, gl.KEEP);
    gl.depthMask(true);
    gl.depthFunc(gl.ALWAYS);
    gl.depthRange(1, 1); // as far away as can be, exactly: the sky behind it has to pass, too
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    gl.depthRange(0, 1);
    gl.depthFunc(gl.LEQUAL);
    gl.colorMask(true, true, true, true);
    gl.bindVertexArray(null);
  }

  pane(layer, { at, x, y, shape }) {
    const { gl } = this;
    if (!layer.view) this.aim(layer); // the scene before the opening may not be drawn itself
    gl.useProgram(this.programs.pane.program);
    const c = this.programs.pane.at;
    gl.uniformMatrix4fv(c.uView, false, layer.view);
    gl.uniform3fv(c.uAt, at);
    gl.uniform3fv(c.uX, x);
    gl.uniform3fv(c.uY, y);
    gl.uniform1f(c.uShape, Math.max(0, SHAPES.indexOf(shape)));
    gl.uniform1f(c.uTime, this.time % 3600);
    gl.bindVertexArray(this.empty);
  }

  /** What lies behind the opening has been drawn; from now on it is as far away as the opening itself. */
  close(layer, pane) {
    const { gl } = this;
    this.pane(layer, pane);
    gl.colorMask(false, false, false, false);
    gl.depthMask(true);
    gl.depthFunc(gl.ALWAYS);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    gl.depthFunc(gl.LEQUAL);
    gl.colorMask(true, true, true, true);
    gl.bindVertexArray(null);
    gl.disable(gl.STENCIL_TEST);
  }

  focus(layer, strength) {
    const { gl, dw, dh } = this;
    const { program, at } = this.programs.focus;
    const { near, far, card, cam } = layer;
    const distance = (card.at[0] - cam.eye[0]) * cam.look[0] + (card.at[1] - cam.eye[1]) * cam.look[1] + (card.at[2] - cam.eye[2]) * cam.look[2];
    strength *= Math.max(0, Math.min(1, distance - 1, (18 - distance) / 3));
    if (strength < .01) return;
    gl.activeTexture(gl.TEXTURE0 + FOCUS);
    gl.bindTexture(gl.TEXTURE_2D, this.focusImage);
    gl.copyTexSubImage2D(gl.TEXTURE_2D, 0, 0, 0, 0, 0, dw, dh);
    gl.enable(gl.DEPTH_TEST);
    gl.depthMask(false);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    gl.useProgram(program);
    gl.bindVertexArray(this.empty);
    gl.uniform2f(at.uSize, dw, dh);
    const r = Math.min(3.5, Math.min(dw, dh) / 320);
    for (let pass = 1; pass <= 2; pass++) {
      const plane = distance * (pass === 1 ? 1.35 : 2.3) + 1;
      gl.uniform1f(at.uPlane, (far + near - 2 * near * far / plane) / (far - near));
      gl.uniform1f(at.uRadius, r * pass * .65);
      gl.uniform1f(at.uOpacity, strength * (pass === 1 ? .68 : .8));
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    }
    gl.bindVertexArray(null);
  }

  scenery(layer) {
    const { scene, mark: p, view } = layer;
    const cue = scene.encore;
    if (!p || this.time <= cue.from || this.time >= cue.till) return;
    const u = (this.time - cue.from) / (cue.till - cue.from);
    const enter = Math.min(1, Math.min(u, 1 - u) / .17);
    const strength = enter * enter * (3 - 2 * enter);
    if (cue.kind === 'pixel') layer.flat = strength * Math.max(0, Math.min(1, (u - .06) / .14, (.72 - u) / .11));
    const project = (i) => view[i] * p[0] + view[4 + i] * p[1] + view[8 + i] * p[2] + view[12 + i];
    const depth = project(3);
    if (depth <= 0) return;
    const { gl } = this;
    gl.disable(gl.DEPTH_TEST);
    gl.depthMask(false);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    const at = this.use('scenery', layer);
    gl.uniform1f(at.uPlane, 0);
    gl.uniform1f(at.uDetail, this.detail);
    gl.uniformMatrix4fv(at.uBack, false, layer.back);
    gl.uniform2f(at.uSize, this.dw, this.dh);
    gl.uniform3f(at.uHero, .5 + .5 * project(0) / depth, .5 + .5 * project(1) / depth, p[3] / (2 * depth * this.lens.ty));
    gl.uniform4f(at.uCue, WORLDS[cue.kind], u, strength, cue.seed);
    gl.bindVertexArray(this.empty);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.enable(gl.DEPTH_TEST);
    if (cue.kind === 'reef' && !cue.sung) {
      const fish = this.use('shoal', layer);
      gl.uniformMatrix4fv(fish.uView, false, view);
      gl.uniform3f(fish.uAt, p[0], p[1], p[2]);
      gl.uniform3fv(fish.uRight, layer.right);
      gl.uniform3fv(fish.uForward, layer.cam.look);
      gl.uniform1f(fish.uProgress, u);
      gl.uniform1f(fish.uStrength, strength);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, 18);
    }
    gl.bindVertexArray(null);
  }

  /** One picture of all `layers`, the farthest first: {place, weather, cam, near, far, start, veil, cut, beam, lamps, sky, heaven, under, over, pane, motes}. `heaven`: another weather above it, seen as from the layer `under` it. `over`: it lies before all
   *  that was drawn; `pane`: it is seen only through this opening in the layer `of`; `bare`: only its sky is there. `among(layer, view, flip)` draws what is not of
   *  the place but in it. */
  draw(layers, { time, pulse, rich, detail, motes, scale, lens }, among) {
    const { gl, canvas } = this;
    this.modelKeys.clear();
    Object.assign(this, { time, pulse, detail, scale, lens, drawn: 0 });
    this.rest(layers.find((l) => l.lamps), time);
    this.dw = Math.round(canvas.width * scale);
    this.dh = Math.round(canvas.height * scale);
    for (const layer of layers) {
      if (layer.scene.atmosphere) layer.gust = weatherAt(layer.scene, time, layer.place.gust ??= {});
      // Take.frame has already aimed each layer for the singer and the words.
      layer.place.shade(layer.weather);
    }
    const wet = layers.find((l) => l.beam > 0.01);
    gl.activeTexture(gl.TEXTURE0 + MIRROR);
    if (wet) {
      gl.bindTexture(gl.TEXTURE_2D, this.grain); // nothing looks into the mirror while it is painted
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.mirrorFrame);
      gl.viewport(0, 0, this.mw, this.mh);
      gl.depthMask(true);
      gl.clear(gl.DEPTH_BUFFER_BIT);
      this.world(wet, true, 0);
      this.heaven(wet, true);
      this.glow(wet, wet.flipped, true);
      among(wet, wet.flipped, true);
      gl.activeTexture(gl.TEXTURE0 + MIRROR);
      gl.bindTexture(gl.TEXTURE_2D, this.mirror);
      gl.generateMipmap(gl.TEXTURE_2D);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, this.dw, this.dh);
    gl.depthMask(true);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    for (let k = 0; k < layers.length; ) { // those that share a depth: first all their matter, then what is seen through openings, and then whatever stands or shines in them
      const group = [];
      do group.push(layers[k++]);
      while (k < layers.length && !layers[k].over);
      const solid = group.filter((l) => !l.pane);
      if (group[0].over) {
        gl.depthMask(true);
        gl.clear(gl.DEPTH_BUFFER_BIT);
      }
      for (const l of solid) if (!l.bare) this.world(l, false, rich);
      for (const l of solid) if (l.sky) this.heaven(l, false);
      if (layers.length === 1 && solid[0]?.card && solid[0].focus * rich > .01) this.focus(solid[0], solid[0].focus * rich);
      for (const l of group) if (l.pane) {
        this.open(l.of, l.pane);
        this.world(l, false, rich);
        if (l.sky) this.heaven(l, false);
        this.glow(l, l.view, false);
        among(l, l.view, false);
        this.close(l.of, l.pane);
      }
      for (const l of solid) if (!l.bare) {
        this.glow(l, l.view, false);
        if (l.lamps && l.card && l.scene.encore) this.scenery(l);
        among(l, l.view, false);
        if (l.motes) this.motes(l, motes * (1 - (l.flat ?? 0)));
      }
    }
    gl.depthMask(true);
    gl.disable(gl.DEPTH_TEST);
  }
}
const ABOVE = [0, 1, 0];
const STILL = new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
export { mul };
