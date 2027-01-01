// Real 3D things on the stage. A solid is one lasting object: cues only say where it is, so it travels, grows and keeps
// its pose while the screen transforms around it. It begins as its own flat picture, in exactly the same place, comes
// alive out of it, turns under the finger and carries words on its parts. Nothing is drawn while nothing moves.
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { MeshoptDecoder } from 'three/addons/libs/meshopt_decoder.module.js';
import { assemble } from './assembly.js';
import { Gestures } from './gestures.js';

const FORM_S = 2.1; // from picture to solid
const TOUR_S = 15; // then it shows itself from all sides once
const EDGE = 10; // px kept free at the edge of the screen
const TOP = 44; // the clock's line, where words do not go
const FOV = 26;
const HALF = (FOV / 2) * (Math.PI / 180);
const FAR = 1 / Math.sin(HALF); // from here a ball of radius 1 fills the view
const PLANE = FAR * Math.tan(HALF); // half the height of the view, measured at the ball's centre
const TILT = 1.35;
const SAYS = 0.08; // her voice above this is speaking
const BREATH_S = 0.35; // a silence this long ends a sentence
const STAYS_S = 1.6; // and no part is left sooner than this
const DONE_S = 2.5; // so long silent, and she has finished
const STAND = [-0.5, 0.12]; // yaw and pitch from which ready models are photographed for their picture (finder.py)
const FITS = 0.6; // below this the picture surely shows another view, and only gives way; above it, the pose is trusted

const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const mix = (a, b, p) => a + (b - a) * p;
const smooth = (p) => { p = clamp(p, 0, 1); return p * p * p * (p * (p * 6 - 15) + 10); };
const follow = (a, b, k, near) => (Math.abs(b - a) < near ? b : a + (b - a) * k);

/** A critically damped spring on o[k], with its speed kept in o.v[k]. */
function spring(o, k, to, w, dt) {
  const v = (o.v[k] ?? 0) + (w * w * (to - o[k]) - 2 * w * (o.v[k] ?? 0)) * dt;
  o[k] += v * dt;
  o.v[k] = v;
  if (Math.abs(to - o[k]) < 2e-4 && Math.abs(v) < 2e-3) [o[k], o.v[k]] = [to, 0];
}

document.head.append(Object.assign(document.createElement('style'), { textContent: `
  .cue [data-material$=".glb"].solid > img { transition: none; filter: none; }
  [data-material$=".glb"] > [data-at] { position: absolute; visibility: hidden; }
  .cue figure[data-assembly] { display:block; position:relative; width:100% !important; height:100% !important; user-select:none; pointer-events:auto; touch-action:none; cursor:grab; overflow:visible; }
  .cue figure[data-assembly] > svg { width:100%; height:100%; }
  .cue figure[data-assembly].solid > svg { visibility:hidden; }
  figure[data-assembly] > [data-at] { position:absolute; visibility:hidden; }
  .solid-tag { position: fixed; inset: 0 auto auto 0; margin: 0; padding: 0; border: 0; background: none; color: inherit; overflow: visible;
    width: max-content; height: auto; max-width: min(46vw, 240px); pointer-events: none; }
  .solid-tag [data-say] { pointer-events: auto; }
  .solid-tag { --halo: oklch(from currentColor clamp(0, (.6 - l) * 99, 1) 0 0 / .65); } /* dark behind light words, light behind dark ones */
  :where(.solid-tag > [data-at]) { display: block; position: relative; text-align: center; line-height: 1.25; text-shadow: 0 0 2px var(--halo), 0 0 9px var(--halo); }
  .solid-tag svg { position: absolute !important; left: 50% !important; top: 50% !important; width: 1px !important; height: 1px !important; overflow: visible !important; }
  .solid-tag.joint { font: 600 clamp(15px, 2.65vw, 23px)/1.25 'Noto Sans KR', sans-serif; color:#edfbff; }
  .solid-tag.joint > [data-at] { border:1px solid #94bdc975; background:#112736eb; border-radius:0.65em; padding:.26em .62em; white-space:nowrap; }
  .solid-tag.joint.lit { color:#ffd47d; }
  .solid-tag.joint.lit > [data-at] { border-color:currentColor; box-shadow:0 0 20px #ffb23d40; }
  .solid-tag.joint path:last-of-type { stroke-width:1.6; }
` }));

// ------------------------------------------------------------------ the engine

const stage = document.getElementById('stage');
const canvas = document.getElementById('solids');
// A multisampled canvas can resolve only the first few meshes of a frame on ANGLE.
const renderer = new THREE.WebGLRenderer({ canvas, alpha: true, antialias: false, powerPreference: 'high-performance' });
renderer.toneMapping = THREE.NeutralToneMapping; // keeps hues; only the brightest highlights are rolled off
renderer.autoClear = false;
renderer.debug.checkShaderErrors = false; // waiting for a link report stalls a frame; compileAsync waits better
const local = new THREE.LoadingManager().setURLModifier((url) => {
  if (!url.startsWith('data:') && new URL(url, location.href).origin !== location.origin) throw new Error('Non-local solid resource');
  return url;
});
const loader = new GLTFLoader(local).setMeshoptDecoder(MeshoptDecoder);
const camera = new THREE.PerspectiveCamera(FOV, 1, FAR - 1.8, FAR + 1.8);
camera.position.z = FAR;
const solids = new Map();
let drawn = null; // what the last frame showed, to leave the GPU alone while it stays true
let still = 0;
let draws = 0;
let lost = false;
canvas.addEventListener('webglcontextlost', () => {
  lost = true;
  canvas.style.visibility = 'hidden';
  for (const s of solids.values()) s.figure?.classList.remove('solid'); // the flat picture stands in
});
canvas.addEventListener('webglcontextrestored', () => {
  lost = false;
  drawn = null;
  air.reset();
});

function tint(name) {
  const c = new THREE.Color((stage.style.getPropertyValue(name) || getComputedStyle(stage).getPropertyValue(name)).trim()); // where it is going, not where it is
  c.to = c.clone();
  return c;
}

const WHITE = new THREE.Color('#ffffff');
/** The light of the scene. White from where the viewer stands, so that things keep their colour; the scene's own colours
 *  come from behind and below, where they draw the outline and live in every reflection. */
const air = {
  colors: [1, 2, 3].map((i) => tint(`--c${i}`)),
  ink: tint('--ink'),
  baked: null,
  age: 9,
  version: 0,
  reset() {
    this.maker = new THREE.PMREMGenerator(renderer);
    this.target = null;
    this.baked = null;
  },
  sphere: new THREE.Mesh(new THREE.SphereGeometry(10, 32, 16), new THREE.ShaderMaterial({
    side: THREE.BackSide, depthWrite: false, toneMapped: false,
    uniforms: { uA: { value: new THREE.Color() }, uB: { value: new THREE.Color() }, uC: { value: new THREE.Color() } },
    vertexShader: 'varying vec3 vD; void main() { vD = position; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.); }',
    fragmentShader: `varying vec3 vD; uniform vec3 uA, uB, uC;
      float lamp(vec3 d, vec3 at, float wide, float soft) { return smoothstep(wide, wide + soft, dot(d, normalize(at))); }
      void main() {
        vec3 d = normalize(vD);
        vec3 c = mix(vec3(.13), vec3(.5), smoothstep(-.8, .9, d.y)) + uC * .22 * smoothstep(.1, 1., -d.y);
        c += 3.4 * lamp(d, vec3(-.55, .8, .75), .74, .16) + .9 * lamp(d, vec3(.9, .1, .7), .7, .3);
        c += uA * 2.4 * lamp(d, vec3(-1., .3, -1.), .5, .5) + uB * 2.4 * lamp(d, vec3(1., .5, -1.05), .5, .5);
        gl_FragColor = vec4(c, 1.);
      }`,
  })),
  scene: new THREE.Scene(),
  step(dt) {
    this.age += dt;
    for (const c of [...this.colors, this.ink]) c.lerp(c.to, 1 - Math.exp(-dt * 3));
    const off = this.baked ? Math.max(...this.colors.map((c, i) => Math.abs(c.r - this.baked[i].r) + Math.abs(c.g - this.baked[i].g) + Math.abs(c.b - this.baked[i].b))) : 9;
    if (off < 0.02 || this.age < 0.12) return; // while the palette changes, the light follows in small steps
    this.age = 0;
    this.baked = this.colors.map((c) => c.clone());
    ['uA', 'uB', 'uC'].forEach((k, i) => { // as light a colour has hue, not darkness
      const c = this.sphere.material.uniforms[k].value.copy(this.colors[i]);
      c.multiplyScalar(1 / Math.max(0.05, c.r, c.g, c.b)).lerp(WHITE, 0.65);
    });
    const old = this.target;
    this.target = this.maker.fromScene(this.scene, 0, 0.1, 20, { size: 128 });
    old?.dispose();
    this.version++;
  },
};
air.scene.add(air.sphere);
air.reset();

// ------------------------------------------------------------------ matter

const NOISE = `
float hash3(vec3 p) { p = fract(p * .3183099 + .1); p *= 17.; return fract(p.x * p.y * p.z * (p.x + p.y + p.z)); }
float noise3(vec3 x) { vec3 i = floor(x), f = fract(x); f = f * f * (3. - 2. * f);
  return mix(mix(mix(hash3(i), hash3(i + vec3(1, 0, 0)), f.x), mix(hash3(i + vec3(0, 1, 0)), hash3(i + vec3(1, 1, 0)), f.x), f.y),
    mix(mix(hash3(i + vec3(0, 0, 1)), hash3(i + vec3(1, 0, 1)), f.x), mix(hash3(i + vec3(0, 1, 1)), hash3(i + vec3(1, 1, 1)), f.x), f.y), f.z); }`;
const FORMING = `uniform float uForm, uHere; uniform vec3 uGlow; uniform vec2 uSpan; uniform sampler2D uPic; uniform vec4 uPicAt; uniform float uAlike;
float wave(vec2 p) { return uForm * 1.36 - .16 - (p.y - uSpan.x) / (uSpan.y - uSpan.x) - .035 * sin(p.x * 7. + uForm * 5.) - .012 * sin(p.x * 23. - uForm * 11.); }
float shine(float e) { return exp(-abs(e) * 20.) * smoothstep(0., .12, uForm) * smoothstep(1., .85, uForm); }`;

/** Material that can begin as a photograph seen from the front, become itself behind a rising line of light, and
 *  dissolve into sparks when it leaves. */
function forming(m, uniforms) {
  const photo = !m.normalMap && !m.metalnessMap && !m.roughnessMap && (m.map || m.vertexColors);
  if (photo) { // its colours were seen by a camera: they already hold their light and are shaded only so that form is felt
    m.toneMapped = false;
    if (m.isMeshStandardMaterial) Object.assign(m, { metalness: 0, roughness: Math.max(m.roughness, 0.7) });
  }
  if (m.transmission > 0) { // the page shines through by itself; refraction would only see emptiness
    m.opacity *= 1 - 0.7 * m.transmission;
    m.transmission = 0;
    m.transparent = true;
  }
  m.onBeforeCompile = (s) => {
    Object.assign(s.uniforms, uniforms);
    s.vertexShader = s.vertexShader.replace('#include <common>', '#include <common>\nvarying vec3 vFront; uniform mat4 uToFront;')
      .replace('#include <project_vertex>', '#include <project_vertex>\nvFront = (uToFront * modelMatrix * vec4(transformed, 1.)).xyz;');
    s.fragmentShader = s.fragmentShader.replace('#include <common>', `#include <common>\nvarying vec3 vFront;${FORMING}${NOISE}`)
      .replace('#include <opaque_fragment>', `${photo ? 'outgoingLight = mix(outgoingLight, diffuseColor.rgb, .6);\n' : ''}#include <opaque_fragment>`)
      .replace('#include <colorspace_fragment>', `#include <colorspace_fragment>
if (uForm < 1.) {
  vec2 p = vFront.xy * ${FAR.toFixed(5)} / (${FAR.toFixed(5)} - vFront.z);
  float e = wave(p), made = smoothstep(0., .22, e);
  vec4 pic = uAlike > 0. ? texture2D(uPic, p * uPicAt.zw + uPicAt.xy) : vec4(0.);
  gl_FragColor.a = mix(pic.a, gl_FragColor.a, made);
  gl_FragColor.rgb = mix(pic.rgb, gl_FragColor.rgb, made) + uGlow * shine(e) * .9;
  if (gl_FragColor.a < .02) discard;
  ${m.transparent ? '' : 'gl_FragColor.rgb *= gl_FragColor.a;'}
}
if (uHere < 1.) {
  float e = uHere * 1.25 - .05 - noise3(vFront * 7.) * .72 - noise3(vFront * 21.) * .28 - .12 * vFront.y;
  if (e < 0.) discard;
  gl_FragColor.rgb += uGlow * exp(-e * 16.);
}`);
  };
  m.customProgramCacheKey = () => `forming${photo ? '-photo' : ''}${m.transparent ? '-clear' : ''}`;
  return m;
}

const ONTO = { blending: THREE.CustomBlending, blendSrc: THREE.OneFactor, blendDst: THREE.OneMinusSrcAlphaFactor, depthTest: false, depthWrite: false, toneMapped: false };

/** What the picture shows beyond the solid's own outline: it gives way first. */
const remainder = (uniforms) => new THREE.Mesh(new THREE.PlaneGeometry(1, 1), new THREE.ShaderMaterial({
  ...ONTO, uniforms,
  vertexShader: 'varying vec2 vUv, vP; void main() { vUv = uv; vec4 w = modelMatrix * vec4(position, 1.); vP = w.xy; gl_Position = projectionMatrix * viewMatrix * w; }',
  fragmentShader: `varying vec2 vUv, vP; ${FORMING}
    void main() { vec4 p = texture2D(uPic, vUv); float a = p.a * (1. - smoothstep(0., .12, wave(vP))) * (1. - uAlike * smoothstep(.02, .42, uForm)); gl_FragColor = vec4(p.rgb * a, a); }`,
}));

/** The light it stands in: on a dark scene a pool in the scene's colour, on a bright one its shadow. */
const ground = (map) => new THREE.Mesh(new THREE.PlaneGeometry(4, 4).rotateX(-Math.PI / 2), new THREE.ShaderMaterial({
  ...ONTO, side: THREE.DoubleSide, uniforms: { uMap: { value: map }, uPool: { value: new THREE.Color() }, uDark: { value: 0 } },
  vertexShader: 'varying vec2 vUv; void main() { vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.); }',
  fragmentShader: `varying vec2 vUv; uniform sampler2D uMap; uniform vec3 uPool; uniform float uDark;
    void main() {
      vec2 g = texture2D(uMap, vUv).rg;
      float r = length(vUv - .5) * 2.;
      float grain = (fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453) - .5) / 255.;
      gl_FragColor = vec4(uPool * (g.g * (1. - .8 * g.r) + grain), g.r * uDark) * smoothstep(1., .7, r);
    }`,
}));

// ------------------------------------------------------------------ knowing the shape

const colorOf = new THREE.Color();
const breath = () => new Promise((r) => setTimeout(r));
const at3 = new THREE.Vector3();

/** Points spread evenly over the surface, with normal and the vertex they belong to; and how far it reaches. */
function survey(model, mixer, length) {
  const meshes = [];
  let count = 0;
  model.traverse((o) => {
    if (!o.isMesh) return;
    const n = Math.floor((o.geometry.index ?? o.geometry.attributes.position).count / 3);
    meshes.push({ o, n });
    count += n;
  });
  const box = new THREE.Box3();
  const corners = [];
  const tris = [];
  const sum = [];
  let total = 0;
  const [a, b, c] = [new THREE.Vector3(), new THREE.Vector3(), new THREE.Vector3()];
  const place = (o, i, v) => o.getVertexPosition(i, v).applyMatrix4(o.matrixWorld);
  const pose = (t) => {
    mixer?.setTime(t * length);
    model.updateMatrixWorld(true);
    model.traverse((o) => o.isSkinnedMesh && o.skeleton.update());
  };
  pose(0);
  const stride = Math.ceil(count / 16000);
  for (const { o, n } of meshes) {
    const idx = o.geometry.index;
    for (let t = 0; t < n; t += stride) {
      const ids = [0, 1, 2].map((k) => (idx ? idx.getX(t * 3 + k) : t * 3 + k));
      place(o, ids[0], a);
      place(o, ids[1], b);
      place(o, ids[2], c);
      for (const v of [a, b, c]) {
        box.expandByPoint(v);
        corners.push(v.x, v.y, v.z);
      }
      total += b.clone().sub(a).cross(c.clone().sub(a)).length();
      tris.push([o, ids]);
      sum.push(total);
    }
  }
  if (!Number.isFinite(total) || total <= 0) throw new Error('No drawable surface');
  const N = 7000;
  const points = new Float64Array(N * 3); // a small thing far from its origin would crumble in 32 bits
  const normals = new Float32Array(N * 3);
  const owner = new Array(N);
  for (let i = 0, t = 0; i < N; i++) {
    while (t < sum.length - 1 && sum[t] < ((i + 0.5) / N) * total) t++;
    const [o, ids] = tris[t];
    let u = (i * 0.7548776662) % 1;
    let w = (i * 0.5698402909) % 1;
    if (u + w > 1) [u, w] = [1 - u, 1 - w];
    place(o, ids[0], a);
    place(o, ids[1], b);
    place(o, ids[2], c);
    at3.copy(a).addScaledVector(b, u).addScaledVector(c, w).addScaledVector(a, -u - w).toArray(points, i * 3);
    b.sub(a).cross(c.sub(a)).normalize().toArray(normals, i * 3);
    owner[i] = [o, ids[0]];
  }
  const still = corners.length;
  for (let k = 1; mixer && k < 6; k++) { // a living thing reaches further than its first pose
    pose(k / 6);
    for (let t = 0; t < tris.length; t += 4) {
      place(tris[t][0], tris[t][1][0], a);
      box.expandByPoint(a);
      corners.push(a.x, a.y, a.z);
    }
  }
  pose(0);
  const centre = box.getCenter(new THREE.Vector3());
  let r = 0;
  for (let i = 0; i < corners.length; i += 3) r = Math.max(r, Math.hypot(corners[i] - centre.x, corners[i + 1] - centre.y, corners[i + 2] - centre.z));
  r ||= 1;
  for (const list of [points, corners]) for (let i = 0; i < list.length; i++) list[i] = (list[i] - centre.getComponent(i % 3)) / r;
  // Its outline while it turns: for every height, how far it reaches from its axis.
  const lo = (box.min.y - centre.y) / r;
  const hi = (box.max.y - centre.y) / r;
  const rings = Array.from({ length: 16 }, () => ({ lo: 9, hi: -9, r: 0 }));
  for (let i = 0; i < corners.length; i += 3) {
    const g = rings[Math.min(15, Math.floor(((corners[i + 1] - lo) / (hi - lo || 1)) * 16))];
    g.lo = Math.min(g.lo, corners[i + 1]);
    g.hi = Math.max(g.hi, corners[i + 1]);
    g.r = Math.max(g.r, Math.hypot(corners[i], corners[i + 2]));
  }
  return { points, normals, owner, corners, first: corners.slice(0, still), centre, r, lo, rings: rings.filter((g) => g.hi >= g.lo) };
}

/** The thing cut out in its picture: where it is, and its coarse outline. */
function readPicture(img) {
  const k = Math.min(1, 256 / Math.max(img.naturalWidth, img.naturalHeight));
  const [w, h] = [Math.max(1, Math.round(img.naturalWidth * k)), Math.max(1, Math.round(img.naturalHeight * k))];
  const c = Object.assign(document.createElement('canvas'), { width: w, height: h }).getContext('2d', { willReadFrequently: true });
  c.drawImage(img, 0, 0, w, h);
  const d = c.getImageData(0, 0, w, h).data;
  let [l, r, t, b] = [w, -1, h, -1];
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      if (d[(y * w + x) * 4 + 3] < 128) continue;
      l = Math.min(l, x); r = Math.max(r, x + 1); t = Math.min(t, y); b = Math.max(b, y + 1);
    }
  }
  if (r < l) return null;
  const grid = new Float32Array(CELLS * CELLS); // how much of each cell is covered
  const size = Math.max(r - l, b - t);
  for (let y = t; y < b; y++) for (let x = l; x < r; x++) if (d[(y * w + x) * 4 + 3] >= 128) grid[cell((x + 0.5 - (l + r) / 2) / size, (y + 0.5 - (t + b) / 2) / size)]++;
  const full = (size / CELLS) ** 2;
  for (let q = 0; q < grid.length; q++) grid[q] = grid[q] < full * 0.3 ? 0 : 1;
  return { img, w: img.naturalWidth, h: img.naturalHeight, l: l / k, r: r / k, t: t / k, b: b / k, grid };
}

const CELLS = 26;
/** The cell that holds x, y of a square around the middle, both -0.5 to 0.5. */
const cell = (x, y) => (clamp(Math.floor((y + 0.5) * CELLS), 0, CELLS - 1) * CELLS + clamp(Math.floor((x + 0.5) * CELLS), 0, CELLS - 1));

/** Where the points lie as seen from yaw and pitch, on the plane through the ball's centre. */
function outline(points, step, yaw, pitch, into) {
  const [cy, sy, cp, sp] = [Math.cos(yaw), Math.sin(yaw), Math.cos(pitch), Math.sin(pitch)];
  let [l, r, b, t] = [9, -9, 9, -9];
  for (let i = 0, k = 0; i < points.length; i += 3 * step, k += 3) {
    const x = points[i] * cy + points[i + 2] * sy;
    const z0 = points[i + 2] * cy - points[i] * sy;
    const y = points[i + 1] * cp - z0 * sp;
    const z = points[i + 1] * sp + z0 * cp;
    const f = FAR / (FAR - z);
    if (into) [into[k], into[k + 1], into[k + 2]] = [x * f, y * f, z];
    if (x * f < l) l = x * f;
    if (x * f > r) r = x * f;
    if (y * f < b) b = y * f;
    if (y * f > t) t = y * f;
  }
  return { l, r, b, t };
}

const flat = new Float32Array(7000 * 3);
/** How far the outline of the solid, seen from there, covers the one in its picture: 0 to 1. */
function fit(body, pic, yaw, pitch) {
  const o = outline(body.points, 1, yaw, pitch, flat);
  const size = Math.max(o.r - o.l, o.t - o.b) || 1;
  const seen = new Uint8Array(CELLS * CELLS);
  for (let k = 0; k < flat.length; k += 3) seen[cell((flat[k] - (o.l + o.r) / 2) / size, ((o.b + o.t) / 2 - flat[k + 1]) / size)] = 1;
  let [both, any] = [0, 0];
  for (let q = 0; q < seen.length; q++) {
    both += seen[q] & pic.grid[q];
    any += seen[q] | pic.grid[q];
  }
  return both / any;
}

/** Where it touches the ground, softly: red is the shadow, green the light around it. */
function footprint(body) {
  const n = 64;
  let near = new Float32Array(n * n);
  let wide = new Float32Array(n * n);
  for (let i = 0; i < body.points.length; i += 3) {
    const x = Math.floor((body.points[i] / 4 + 0.5) * n);
    const y = Math.floor((0.5 - body.points[i + 2] / 4) * n);
    const h = body.points[i + 1] - body.lo;
    near[y * n + x] = Math.max(near[y * n + x], Math.exp(-h * 5));
    wide[y * n + x] = Math.max(wide[y * n + x], Math.exp(-h * 1.2));
  }
  const blur = (src, times) => {
    for (let k = 0; k < times; k++) {
      const out = new Float32Array(n * n);
      for (let y = 1; y < n - 1; y++) for (let x = 1; x < n - 1; x++) {
        const p = y * n + x;
        out[p] = (src[p] * 4 + (src[p - 1] + src[p + 1] + src[p - n] + src[p + n]) * 2 + src[p - n - 1] + src[p - n + 1] + src[p + n - 1] + src[p + n + 1]) / 16;
      }
      src = out;
    }
    return src;
  };
  near = blur(near, 4);
  wide = blur(wide, 34);
  const [a, b] = [Math.max(...near) || 1, Math.max(...wide) || 1];
  const data = new Uint8Array(n * n * 4);
  for (let p = 0; p < n * n; p++) [data[p * 4], data[p * 4 + 1]] = [(255 * near[p]) / a, (255 * wide[p]) / b];
  const map = new THREE.DataTexture(data, n, n);
  map.flipY = true;
  map.minFilter = map.magFilter = THREE.LinearFilter;
  map.needsUpdate = true;
  return map;
}

// ------------------------------------------------------------------ one thing

const matrix = new THREE.Matrix4();
const euler = new THREE.Euler();

/** GLTFLoader owns its decoded bitmaps, not just the GPU copies that Three releases. */
function releaseMeshes(root) {
  const textures = new Set();
  root.traverse((o) => {
    o.geometry?.dispose();
    o.skeleton?.dispose();
    if (o.isInstancedMesh) o.dispose();
    if (!o.material) return;
    for (const m of [o.material].flat()) {
      for (const t of Object.values(m)) if (t?.isTexture) textures.add(t);
      for (const u of Object.values(m.uniforms ?? {})) if (u.value?.isTexture) textures.add(u.value);
      m.dispose();
    }
  });
  for (const t of textures) {
    t.dispose();
    t.image?.close?.();
  }
}

class Solid {
  constructor(id, figure) {
    this.id = id;
    this.v = {};
    this.yaw = this.pitch = 0;
    this.front = { yaw: STAND[0], pitch: STAND[1] };
    this.zoom = 1;
    this.panX = this.panY = 0;
    this.keep = false;
    this.tour = 0;
    this.idle = 0;
    this.waited = 0;
    this.form = 0;
    this.here = 1;
    this.music = 0;
    this.tags = [];
    this.part = -1; // which of its parts her voice has come to
    this.stayed = this.quiet = 0;
    this.focus = null;
    this.uniforms = {
      uForm: { value: 0 }, uHere: { value: 1 }, uGlow: { value: new THREE.Vector3(1, 1, 1) }, uSpan: { value: new THREE.Vector2(-1, 1) },
      uPic: { value: null }, uPicAt: { value: new THREE.Vector4() }, uAlike: { value: 0 }, uToFront: { value: new THREE.Matrix4() },
    };
    this.scene = new THREE.Scene();
    this.key = new THREE.DirectionalLight('#ffffff', 0.7);
    this.key.position.set(-1.2, 2.2, 2.6);
    this.turn = new THREE.Group();
    this.rest = remainder(this.uniforms); // there from the start, so that its shader is made in the background with the others
    this.rest.renderOrder = -1;
    this.rest.frustumCulled = this.rest.visible = false;
    this.scene.add(this.key, this.turn, this.rest);
    this.queue = Promise.resolve(); // the models that arrive are shown one after the other
    this.shown = this.made = false;
    if (figure.hasAttribute('data-assembly')) {
      const model = assemble(figure.dataset.assembly);
      if (!model) {
        this.failed = true;
        return;
      }
      this.rig = model.rig;
      this.form = 1;
      this.adopt(model, true);
      return;
    }
    // A quick model of the same picture may come first (tools/flito); the made one replaces it in place when it arrives.
    const quick = loader.loadAsync(`media/materials/${id.replace(/\.glb$/, '-fast.glb')}`).then((g) => this.adopt(g)).catch(() => {});
    loader.loadAsync(`media/materials/${id}`).then((g) => this.adopt(g, true)).catch(async (e) => {
      await quick; // the quick one may still be on its way, and then it stays
      if (!this.shown) this.fail(e);
    });
  }

  fail(error) {
    if (this.dead) return;
    this.failed = true;
    this.ready = false;
    // The poster stays, but even tags still projecting onto it no longer have a surface to outline.
    for (const t of this.tags) t.box.remove();
    this.tags.length = 0;
    for (let i = leaving.length - 1; i >= 0; i--) {
      if (leaving[i].solid !== this) continue;
      leaving[i].box.remove();
      leaving.splice(i, 1);
    }
    this.x = this.y = this.s = this.at = null;
    this.dispose();
    this.turn.clear();
    this.body = this.mixer = null;
    console.warn(`solid ${this.id}: ${error?.message ?? 'unavailable'}`);
  }

  /** A model of this solid has arrived: the first one shows, and a made one replaces a quick one in place. */
  adopt(gltf, made = false) {
    this.queue = this.queue.then(async () => {
      if (this.dead || (this.made && !made)) return releaseMeshes(gltf.scene);
      this.made ||= made;
      await this.take(gltf);
    }).catch((e) => {
      if (!this.shown && made) this.fail(e);
      else console.warn(`solid ${this.id}: ${e?.message ?? 'a model could not be shown'}`);
    });
    return this.queue;
  }

  async take(gltf) {
    const model = gltf.scene;
    if (this.dead) return releaseMeshes(model);
    const next = new THREE.Group(); // prepared out of sight: what is shown stays until this one is ready
    next.visible = false;
    next.add(model);
    try {
      model.traverse((o) => {
        o.frustumCulled = false; // it is always looked at
        if (!o.isMesh) return;
        if (!o.geometry.attributes.normal) o.geometry.computeVertexNormals();
        for (const m of [o.material].flat()) if (!m.formed) forming(m, this.uniforms).formed = true;
      });
      const clip = gltf.animations[0];
      const mixer = clip ? new THREE.AnimationMixer(model) : null;
      mixer?.clipAction(clip).play();
      const body = survey(model, mixer, clip?.duration); // before it hangs in the turned group, so in its own space
      this.turn.add(next); // own the resources before the first yield
      await breath();
      if (this.dead) return;
      const unit = new THREE.Group();
      unit.scale.setScalar(1 / body.r);
      unit.add(model);
      model.position.sub(body.centre);
      next.add(unit);
      const floor = ground(footprint(body));
      floor.position.y = body.lo - 0.005;
      floor.renderOrder = -2;
      next.add(floor);
      this.scene.environment = air.target.texture;
      const textures = new Set();
      next.traverse((o) => o.isMesh && [o.material].flat().forEach((m) => Object.values(m).forEach((t) => t?.isTexture && textures.add(t))));
      for (const t of textures) { // one upload per frame, so that nothing on the screen stutters
        renderer.initTexture(t);
        await new Promise(requestAnimationFrame);
        if (this.dead) return;
      }
      await renderer.compileAsync(next, camera, this.scene);
      if (this.dead) return;
      // All at once, between two frames: the one shown until now goes.
      for (const o of [...this.turn.children]) {
        if (o === next) continue;
        this.turn.remove(o);
        releaseMeshes(o);
      }
      next.visible = true;
      this.floor = floor;
      this.mixer = mixer;
      this.body = body;
      const pose = gltf.asset.extras?.pose; // a thing made from a photograph knows from where that was taken
      if (pose) [this.front.yaw, this.front.pitch] = pose;
      this.room = this.edge = drawn = null;
      this.shown = true;
      if (this.ready) for (const t of this.tags) t.aim(); // the words point at the new surface
    } catch (e) {
      this.turn.remove(next);
      releaseMeshes(next);
      throw e;
    }
  }

  /** The solid is ready and its flat picture stands still: everything needed to begin exactly as that picture. */
  begin() {
    this.begun = true;
    const { body, pic } = this;
    if (pic) {
      this.fit = fit(body, pic, this.front.yaw, this.front.pitch);
      const o = outline(body.first, 1, this.front.yaw, this.front.pitch);
      const per = Math.sqrt(((o.r - o.l) * (o.t - o.b)) / ((pic.r - pic.l) * (pic.b - pic.t))); // units per pixel of the picture
      pic.per = per;
      // The ball's centre, in pixels of the picture.
      pic.cx = (pic.l + pic.r) / 2 - (o.l + o.r) / 2 / per;
      pic.cy = (pic.t + pic.b) / 2 + (o.t + o.b) / 2 / per;
      const map = new THREE.Texture(pic.img);
      map.generateMipmaps = true;
      map.needsUpdate = true;
      this.uniforms.uPic.value = map;
      renderer.initTexture(map);
      this.uniforms.uAlike.value = this.fit > FITS ? 1 : 0;
      this.uniforms.uPicAt.value.set(pic.cx / pic.w, 1 - pic.cy / pic.h, 1 / (pic.w * per), 1 / (pic.h * per));
      this.rest.scale.set(pic.w * per, pic.h * per, 1);
      this.rest.position.set((pic.w / 2 - pic.cx) * per, (pic.cy - pic.h / 2) * per, 0);
      this.rest.visible = true;
      this.uniforms.uSpan.value.set(Math.min(o.b, (pic.cy - pic.b) * per), Math.max(o.t, (pic.cy - pic.t) * per));
    } else {
      const o = outline(body.first, 1, this.front.yaw, this.front.pitch);
      this.uniforms.uSpan.value.set(o.b, o.t);
    }
    this.yaw = this.front.yaw;
    this.pitch = this.front.pitch;
    for (const t of this.tags) t.aim();
    this.ready = true;
  }

  /** The figure that holds its place now, and the words on it. */
  hold(figure) {
    if (figure === this.figure) return;
    const before = this.tags;
    this.figure = figure;
    drawn = null;
    if (this.rig) {
      for (const [name, joint] of this.rig.labels) {
        const el = document.createElement('span');
        el.dataset.at = name;
        el.textContent = joint.text;
        figure.append(el);
      }
    }
    this.tags = [...figure.querySelectorAll('[data-at]')].map((el) => new Tag(el, this, before));
    this.part = -1; // new words, from the first of them
    this.focus = null;
    leaving.push(...before.filter((t) => !t.heir));
  }

  /** The picture as it stands on the screen: the ball's centre and radius, in px. */
  pictured() {
    const { pic, spot } = this;
    const k = Math.min(spot.w / pic.w, spot.h / pic.h);
    const per = pic.per ?? 2 / Math.hypot(pic.r - pic.l, pic.b - pic.t);
    return { x: spot.x + spot.w / 2 + ((pic.cx ?? (pic.l + pic.r) / 2) - pic.w / 2) * k, y: spot.y + spot.h / 2 + ((pic.cy ?? (pic.t + pic.b) / 2) - pic.h / 2) * k, s: k / per };
  }

  /** The room it needs while it turns at this pitch, for a radius of 1. */
  reach(pitch) {
    if (this.room?.pitch === pitch) return this.room;
    const [cp, sp] = [Math.cos(pitch), Math.sin(pitch)];
    let [x, t, b] = [0, -9, 9];
    for (const g of this.body.rings) {
      for (const y of [g.lo, g.hi]) {
        for (let a = 0; a < 12; a++) {
          const z0 = g.r * Math.sin((a * Math.PI) / 6);
          const f = FAR / (FAR - y * sp - z0 * cp);
          x = Math.max(x, g.r * Math.abs(Math.cos((a * Math.PI) / 6)) * f);
          t = Math.max(t, (y * cp - z0 * sp) * f);
          b = Math.min(b, (y * cp - z0 * sp) * f);
        }
      }
    }
    return (this.room = { pitch, x, t, b });
  }

  /** Its outline as it is turned now: for each row from top to bottom, how far it goes left and right, for a radius of 1. */
  outline() {
    const { points } = this.body;
    if (this.edge?.yaw === this.yaw && this.edge.pitch === this.pitch) return this.edge;
    const o = outline(points, 3, this.yaw, this.pitch, flat);
    const rows = Array.from({ length: 24 }, () => [9, -9]);
    for (let k = 0; k < points.length / 3; k += 3) {
      const q = rows[clamp(Math.floor(((o.t - flat[k + 1]) / (o.t - o.b || 1)) * 24), 0, 23)];
      if (flat[k] < q[0]) q[0] = flat[k];
      if (flat[k] > q[1]) q[1] = flat[k];
    }
    return (this.edge = { yaw: this.yaw, pitch: this.pitch, t: o.t, b: o.b, rows });
  }

  /** Where it belongs when nobody touches it: filling its place, a little beyond it if turning needs that. */
  home(W, H) {
    const { spot } = this;
    const r = this.reach(this.front.pitch);
    const inside = Math.min(spot.w / (2 * r.x), spot.h / (r.t - r.b));
    let s = this.pic ? Math.max(inside, Math.min(this.pictured().s, inside * 1.25)) : inside;
    if (this.rig) s *= 0.86;
    else if (this.tags.length) { // words need air beside it
      const word = Math.max(...this.tags.map((t) => t.w ?? 0));
      s = Math.min(s, Math.max(0.6 * s, (W - 2 * (EDGE + word + 18)) / (2 * r.x)));
    }
    const most = Math.min((W - 2 * EDGE) / (2 * r.x), (H - 2 * EDGE) / (r.t - r.b));
    const to = { s: Math.min(s, most) };
    to.x = spot.x + spot.w / 2;
    to.y = spot.y + spot.h / 2 + (to.s * (r.t + r.b)) / 2;
    return to;
  }

  step(dt, W, H, beat) {
    this.uniforms.uForm.value = this.form = Math.min(1, this.form + dt / FORM_S);
    if (this.form === 1 && this.rest) {
      this.scene.remove(this.rest);
      this.rest.geometry.dispose();
      this.rest.material.dispose();
      this.uniforms.uPic.value?.dispose(); // there is none when the picture never came
      this.rest = this.uniforms.uPic.value = null;
    }
    this.music += ((beat.pulse > 0.02 ? 1 : 0) - this.music) * (1 - Math.exp(-dt * 1.2));
    if (this.music < 0.002) this.music = 0;
    this.mixer?.update(dt);
    this.idle += dt;
    if (this.rig) {
      const name = this.figure.lessonPart || '';
      this.rig.update(name, dt);
      this.focus = this.tags.find((t) => t.el.dataset.at === name);
    } else this.narrate(dt, beat);
    if (!this.held) this.move(dt, beat);

    // Where it is. The finger may pull it beyond the edges; without the finger it is always whole.
    const home = this.home(W, H);
    if (this.form < 1 && this.pic) {
      const p = this.pictured();
      const e = smooth(this.form * 1.15 - 0.15);
      for (const k of ['x', 'y', 's']) home[k] = mix(p[k], home[k], e);
    }
    const k = 1 - Math.exp(-dt * 7);
    this.at ??= { ...home };
    if (this.form < 0.15) Object.assign(this.at, home);
    for (const a of ['x', 'y', 's']) this.at[a] = follow(this.at[a], home[a], k, 0.03);
    const r = this.reach(this.pitch);
    const most = Math.min((W - 2 * EDGE) / (2 * r.x), (H - 2 * EDGE) / (r.t - r.b));
    if (this.rig && !this.held && !this.keep) {
      const joint = this.focus?.joint;
      const magnify = joint?.zoom ?? 1;
      spring(this, 'zoom', magnify, 10, dt);
      if (magnify > 1) joint.group.getWorldPosition(at3);
      const s = magnify > 1 ? (FAR / (FAR - at3.z)) * this.at.s * this.zoom : 0;
      spring(this, 'panX', s ? -at3.x * s : 0, 9, dt);
      spring(this, 'panY', s ? at3.y * s : 0, 9, dt);
    } else if (!this.held && !this.keep) {
      spring(this, 'zoom', Math.min(1, most / this.at.s), 8, dt);
      const s = this.at.s * this.zoom;
      const [hx, up, down] = [s * r.x, s * r.t, -s * r.b];
      const x = clamp(this.at.x, Math.min(W / 2, EDGE + hx), Math.max(W / 2, W - EDGE - hx));
      const y = clamp(this.at.y, Math.min(H / 2 + (up - down) / 2, EDGE + up), Math.max(H / 2 + (up - down) / 2, H - EDGE - down));
      const whole = this.pic ? smooth(this.form * 2) : 1; // it begins where its picture is, even if that is cut
      spring(this, 'panX', (x - this.at.x) * whole, 8, dt);
      spring(this, 'panY', (y - this.at.y) * whole, 8, dt);
    }
    const kick = this.music * beat.pulse * (0.02 + 0.07 * beat.bass);
    this.x = this.at.x + this.panX;
    this.y = this.at.y + this.panY;
    this.s = this.at.s * this.zoom * (1 + kick);
    this.squash = kick * 0.7;
    this.lift = this.music * (0.35 * beat.bass + 0.5 * beat.pulse * beat.bass);
  }

  /** Her voice goes through its parts: each new sentence brings the next one to the front, and after the last the whole thing. */
  narrate(dt, beat) {
    if (!this.tags.length || this.music || this.keep || this.form < 1) {
      this.focus = null;
      return;
    }
    this.stayed += dt;
    if (beat.voice > SAYS) {
      if (this.part < 0 || (this.quiet > BREATH_S && this.stayed > STAYS_S)) {
        this.part++;
        this.stayed = 0;
      }
      this.quiet = 0;
    } else if ((this.quiet += dt) > DONE_S) this.part = -1;
    this.focus = this.tags[this.part]?.point ? this.tags[this.part] : null;
  }

  /** The user's view takes precedence over the tour and the speaker. */
  move(dt, beat) {
    const { front } = this;
    const calm = this.tags.length > 0; // a part that is spoken of stays in sight
    if (this.keep) return;
    let to = front.yaw;
    if (this.rig && this.rig.active) {
      this.tour = 1;
      to = front.yaw;
    } else if (this.focus) { // the part she speaks of comes towards him, a little from the side so that its word stays beside it
      this.tour = 1;
      const { x, z } = this.focus.point;
      const facing = x * x + z * z > 0.04 ? 0.35 - Math.atan2(x, z) : front.yaw; // a part on the axis is seen from the front
      to = this.yaw + Math.atan2(Math.sin(facing - this.yaw), Math.cos(facing - this.yaw));
    } else if (this.tour < 1) {
      if (this.form > 0.2 || !this.pic) this.tour = Math.min(1, this.tour + dt / (calm ? TOUR_S * 0.6 : TOUR_S));
      const p = this.tour;
      to = calm ? front.yaw + 0.6 * Math.sin(p * 2 * Math.PI) * smooth(p * 4) * smooth((1 - p) * 4) : front.yaw + 2 * Math.PI * (p * p * (3 - 2 * p));
      if (p === 1 && !calm) this.yaw -= 2 * Math.PI; // all the way round is the front again
      if (p === 1) to = front.yaw;
    }
    if (this.music) {
      if (calm) to += this.music * 0.35 * Math.sin(this.idle * 0.9);
      else if (this.tour === 1) {
        this.dance = (this.dance ?? 0) + this.music * (0.3 + 1.6 * beat.pulse * beat.bass) * dt;
        to += this.dance;
      }
    } else if (this.dance) { // the song is over: on to the front, the short way
      this.yaw -= this.dance - Math.atan2(Math.sin(this.dance), Math.cos(this.dance));
      this.dance = 0;
    }
    if (!this.focus && this.tour === 1 && !this.music) to = this.yaw + Math.atan2(Math.sin(to - this.yaw), Math.cos(to - this.yaw));
    spring(this, 'yaw', to, 3.2, dt);
    spring(this, 'pitch', front.pitch, 3.2, dt);
  }

  /** Back to the front the short way, in its own size. */
  reset() {
    this.keep = false;
    this.v = {};
    this.pitch = Math.atan2(Math.sin(this.pitch), Math.cos(this.pitch));
    this.tour = 1;
    this.dance = 0;
    this.yaw = this.front.yaw + Math.atan2(Math.sin(this.yaw - this.front.yaw), Math.cos(this.yaw - this.front.yaw));
  }

  /** Everything that decides how it looks right now. */
  sign(out) {
    out.push(this.x, this.y, this.s * 4, this.yaw * 200, this.pitch * 200, this.form * 900, this.here * 900, this.squash * 200, this.lift * 60, this.mixer ? this.mixer.time * 99 : 0);
    if (this.rig) out.push(this.rig.phase * 100, this.tags.indexOf(this.focus));
  }

  /** The view is the whole stage, shifted so that the thing sits in its place: nothing clips it when it is pulled larger. */
  draw(W, H) {
    this.turn.rotation.set(this.pitch, this.yaw, 0);
    this.turn.scale.set(1 - this.squash * 0.5, 1 + this.squash, 1 - this.squash * 0.5);
    this.turn.updateMatrixWorld(true);
    this.uniforms.uToFront.value.makeRotationFromEuler(euler.set(this.front.pitch, this.front.yaw, 0)).multiply(matrix.copy(this.turn.matrixWorld).invert());
    this.uniforms.uHere.value = this.here;
    this.uniforms.uGlow.value.setFromColor(colorOf.copy(air.colors[0]).convertLinearToSRGB());
    this.scene.environment = air.target.texture;
    this.scene.environmentIntensity = 1 + this.lift;
    const dark = smooth((0.299 * air.ink.r + 0.587 * air.ink.g + 0.114 * air.ink.b) * 3 - 0.6); // bright ink: a dark scene
    const seen = smooth(this.form * 1.6 - 0.5) * this.here * smooth(((this.pitch + 0.2) / 0.3)) ;
    const g = this.floor.material.uniforms;
    g.uPool.value.copy(air.colors[0]).convertLinearToSRGB().multiplyScalar(seen * dark * (0.22 + 0.5 * this.lift));
    g.uDark.value = seen * mix(0.42, 0.2, dark);
    camera.aspect = W / H;
    camera.zoom = (this.s * PLANE * 2) / H;
    camera.setViewOffset(W, H, W / 2 - this.x, H / 2 - this.y, W, H);
    if (this.rig) {
      const { x, y, w, h } = this.spot;
      renderer.setScissor(x, H - y - h, w, h);
      renderer.setScissorTest(true);
      try { renderer.render(this.scene, camera); } finally { renderer.setScissorTest(false); }
    } else renderer.render(this.scene, camera);
  }

  dispose() {
    if (this.dead) return;
    this.dead = true;
    releaseMeshes(this.scene);
    for (const tag of this.tags) tag.box.remove();
    gestures.forget(this);
    this.figure?.classList.remove('solid');
  }
}

// ------------------------------------------------------------------ words on its parts

let leaving = []; // words whose figure is no longer the one that counts
const YAWS = 24;
const PITCHES = 7;
const SVG = 'http://www.w3.org/2000/svg';

class Tag {
  constructor(el, solid, before) {
    this.el = el;
    this.solid = solid;
    this.want = new THREE.Vector3(...el.dataset.at.trim().split(/[\s,]+/).map(Number).concat(0, 0, 0).slice(0, 3).map((n) => (Number.isFinite(n) ? n : 0)));
    this.text = el.textContent;
    this.alpha = 0;
    // The browser's top layer: above the solid, yet still inside its cue, whose styles go on applying.
    this.box = Object.assign(document.createElement('div'), { className: 'solid-tag', popover: 'manual' });
    this.line = document.createElementNS(SVG, 'svg');
    this.line.innerHTML = '<path style="fill:none;stroke:var(--halo);stroke-width:3;stroke-opacity:.6"/><path style="fill:none;stroke:currentColor;stroke-opacity:.8"/><circle r="2.4" style="fill:currentColor"/>';
    el.replaceWith(this.box);
    el.append(this.line); // inside the word, whose colour it shares
    this.box.append(el);
    const old = before.find((t) => !t.heir && t.text === this.text);
    if (old) { // the same words in the next moment go on from where they are
      old.heir = this;
      old.box.remove();
      Object.assign(this, { x: old.x, y: old.y, alpha: old.alpha });
    }
    if (solid.ready) this.aim();
  }

  /** Finds the spot on the real surface that was meant, and from where it can be seen. */
  aim() {
    this.joint = this.solid.rig?.labels.get(this.el.dataset.at);
    if (this.joint) {
      this.box.classList.add('joint');
      this.point = new THREE.Vector3();
      return;
    }
    const { points, normals, owner } = this.solid.body;
    const { yaw, pitch } = this.solid.front;
    matrix.makeRotationFromEuler(euler.set(pitch, yaw, 0));
    let best = 0;
    let least = Infinity;
    for (let i = 0; i < points.length; i += 3) {
      at3.fromArray(points, i).applyMatrix4(matrix).sub(this.want);
      const d = at3.x * at3.x + at3.y * at3.y + at3.z * at3.z * 0.35; // depth is what one guesses worst
      if (d < least) [least, best] = [d, i];
    }
    this.owner = owner[best / 3];
    this.point = new THREE.Vector3().fromArray(points, best);
    const n = at3.fromArray(normals, best).clone();
    this.open = new Float32Array(YAWS * PITCHES);
    for (let j = 0; j < PITCHES; j++) {
      const p = mix(-TILT, TILT, j / (PITCHES - 1));
      for (let i = 0; i < YAWS; i++) {
        const y = (i * 2 * Math.PI) / YAWS;
        const [vx, vy, vz] = [-Math.sin(y) * Math.cos(p), Math.sin(p), Math.cos(y) * Math.cos(p)]; // towards the viewer
        let hit = n.x * vx + n.y * vy + n.z * vz < -0.12 ? 2 : 0;
        for (let q = 0; q < points.length && hit < 2; q += 9) {
          const [dx, dy, dz] = [points[q] - this.point.x, points[q + 1] - this.point.y, points[q + 2] - this.point.z];
          const along = dx * vx + dy * vy + dz * vz;
          if (along > 0.12 && dx * dx + dy * dy + dz * dz - along * along < 0.0036) hit++;
        }
        this.open[j * YAWS + i] = hit < 2 ? 1 : 0;
      }
    }
  }

  visible() {
    const y = ((((this.solid.yaw / (2 * Math.PI)) % 1) + 1) % 1) * YAWS;
    const p = clamp((this.solid.pitch / TILT + 1) / 2, 0, 1) * (PITCHES - 1);
    const [i, j] = [Math.floor(y), Math.min(PITCHES - 2, Math.floor(p))];
    const o = (a, b) => this.open[b * YAWS + (a % YAWS)];
    return smooth((mix(mix(o(i, j), o(i + 1, j), y - i), mix(o(i, j + 1), o(i + 1, j + 1), y - i), p - j) - 0.25) * 2);
  }

  /** The part's place on the screen; false while nothing is known of it. */
  project() {
    const s = this.solid;
    let [x, y] = [null, null];
    if (s.pic && s.form < 1) { // still a picture: its own plane is all there is
      const p = s.pictured();
      [x, y] = [p.x + this.want.x * p.s, p.y - this.want.y * p.s];
      this.shown = this.want.z > -0.5 ? 1 : 0;
    }
    if (s.ready && s.x != null && this.point) {
      if (this.joint) {
        this.joint.anchor.getWorldPosition(this.point).applyMatrix4(matrix.copy(s.turn.matrixWorld).invert());
      } else if (s.mixer) {
        const [o, i] = this.owner;
        this.point.copy(o.getVertexPosition(i, at3).applyMatrix4(o.matrixWorld).applyMatrix4(matrix.copy(s.turn.matrixWorld).invert()));
      }
      at3.copy(this.point).applyMatrix4(s.turn.matrixWorld);
      const f = (FAR / (FAR - at3.z)) * s.s;
      const e = x == null ? 1 : smooth(s.form);
      x = mix(x ?? 0, s.x + at3.x * f, e);
      y = mix(y ?? 0, s.y - at3.y * f, e);
      if (this.joint) this.shown = 1;
      else if (e > 0.5) this.shown = x == null ? 0 : this.visible() * (s.pic ? 1 : smooth(s.form * 3 - 2));
    }
    [this.ax, this.ay] = [x, y];
    return x != null;
  }
}

function placeTags(dt, W, H) {
  const all = [];
  for (const s of solids.values()) {
    for (const t of s.tags) {
      if (!t.project()) continue;
      t.goal = s.absent || (s.held && s.zoom > 2.2) ? 0 : s.focus && s.focus !== t ? t.shown * 0.3 : t.shown;
      if (t.joint && !s.absent) {
        const part = s.rig.active;
        const lit = s.focus === t;
        t.box.classList.toggle('lit', lit);
        const close = s.focus?.joint?.zoom > 1;
        const { x, y, w, h } = s.spot;
        const outside = t.ax < x || t.ax > x + w || t.ay < y || t.ay > y + h;
        t.goal = outside || (close && !lit && !s.keep) ? 0 : !part || lit ? 1 : 0.52;
      }
      if (t.goal > 0.01 && !t.on) {
        t.on = true;
        t.box.showPopover(); // from here on its own entrance plays
      }
      if (t.on) all.push(t);
    }
  }
  const k = 1 - Math.exp(-dt * 11);
  const fade = 1 - Math.exp(-dt * 7);
  for (const t of all) {
    const s = t.solid;
    [t.w, t.h] = [t.box.offsetWidth, t.box.offsetHeight];
    // Beside the thing or above it, never on it if the screen has room.
    const e = s.x != null && s.outline();
    const [cx, top, low] = e ? [s.x, s.y - e.t * s.s, s.y - e.b * s.s] : [s.spot.x + s.spot.w / 2, s.spot.y, s.spot.y + s.spot.h];
    const away = (t.ax - cx) / (low - top);
    if (t.side == null || Math.abs(away) > 0.1) t.side = Math.sign(away) || 1;
    const high = (t.ay - top) / (low - top);
    let [x, y] = [t.ax + t.side * (22 + t.w / 2), t.ay];
    if (high < 0.12 || high > 0.88) [x, y] = [t.ax + t.side * 14, high < 0.5 ? top - 16 - t.h / 2 : low + 16 + t.h / 2];
    else if (e) {
      const row = (v) => clamp(Math.floor(((v - top) / (low - top)) * 24), 0, 23);
      for (let q = row(y - t.h / 2); q <= row(y + t.h / 2); q++) {
        const [l, r] = e.rows[q];
        x = t.side < 0 ? Math.min(x, s.x + l * s.s - 16 - t.w / 2) : Math.max(x, s.x + r * s.s + 16 + t.w / 2);
      }
    }
    t.x = t.x == null ? x : follow(t.x, x, k, 0.05);
    t.y = t.y == null ? y : follow(t.y, y, k, 0.05);
    t.alpha = follow(t.alpha, t.goal, fade, 0.004);
  }
  // Words push each other aside and stay on the screen.
  const real = all.filter((t) => t.alpha > 0.03 || t.goal > 0.03);
  for (let n = 0; n < 12; n++) {
    let clash = false;
    for (let i = 0; i < real.length; i++) {
      for (let j = i + 1; j < real.length; j++) {
        const [a, b] = [real[i], real[j]];
        const ox = (a.w + b.w) / 2 + 8 - Math.abs(a.x - b.x);
        const oy = (a.h + b.h) / 2 + 5 - Math.abs(a.y - b.y);
        if (ox <= 0 || oy <= 0) continue;
        clash = true;
        const axis = oy <= ox ? 'y' : 'x';
        const way = (a[axis] - b[axis] || i - j) < 0 ? -1 : 1;
        const by = (Math.min(ox, oy) / 2 + 0.1) * way;
        a[axis] += by;
        b[axis] -= by;
      }
    }
    for (const t of real) {
      const room = t.joint && t.solid.spot;
      const left = room ? Math.max(EDGE, room.x) : EDGE;
      const right = room ? Math.min(W - EDGE, room.x + room.w) : W - EDGE;
      const top = room ? Math.max(TOP, room.y) : TOP;
      const bottom = room ? Math.min(H - EDGE, room.y + room.h) : H - EDGE;
      t.x = clamp(t.x, left + t.w / 2, right - t.w / 2);
      t.y = clamp(t.y, top + t.h / 2, bottom - t.h / 2);
    }
    if (!clash) break;
  }
  for (const t of all) {
    t.box.style.opacity = t.alpha.toFixed(3);
    t.box.style.visibility = t.alpha > 0.01 ? '' : 'hidden';
    t.box.style.translate = `${(t.x - t.w / 2).toFixed(2)}px ${(t.y - t.h / 2).toFixed(2)}px`;
    const [dx, dy] = [t.ax - t.x, t.ay - t.y];
    const edge = Math.min(1, Math.min((t.w / 2 + 3) / Math.max(1e-3, Math.abs(dx)), (t.h / 2 + 2) / Math.max(1e-3, Math.abs(dy))));
    t.line.style.display = edge < 1 ? '' : 'none';
    const d = `M${(dx * edge).toFixed(1)} ${(dy * edge).toFixed(1)}L${dx.toFixed(1)} ${dy.toFixed(1)}`;
    const [under, over, dot] = t.line.children;
    under.setAttribute('d', d);
    over.setAttribute('d', d);
    dot.setAttribute('cx', dx.toFixed(1));
    dot.setAttribute('cy', dy.toFixed(1));
    dot.setAttribute('r', t.solid.focus === t ? 5 : 2.4);
  }
  leaving = leaving.filter((t) => {
    t.alpha -= dt * 3.5;
    if (t.alpha <= 0 || !t.box.isConnected) return t.box.remove();
    t.box.style.visibility = 'visible';
    t.box.style.opacity = t.alpha.toFixed(3);
    return true;
  });
}

// ------------------------------------------------------------------ every frame

/** Its flat picture has arrived and is no longer moving in. */
function settled(s, f) {
  const img = f.querySelector(':scope > img');
  if (!img) return true;
  if (!img.complete || !img.naturalWidth) return false;
  if (!s.pic && !s.blank) s.blank = !(s.pic = readPicture(img));
  return !img.closest('.cue').getAnimations({ subtree: true }).some((a) => a.playState === 'running' && a.effect.target.contains(img) && a.effect.getComputedTiming().iterations !== Infinity);
}

/** A scene has set its colours. */
export function light(colors, ink) {
  air.colors.forEach((c, i) => colors[i] && c.to.set(colors[i]));
  if (ink) air.ink.to.set(ink);
}

let size = '';
function resize(W, H) {
  const px = Math.min(devicePixelRatio, 2);
  if (size === `${W}x${H}x${px}`) return;
  size = `${W}x${H}x${px}`;
  renderer.setDrawingBufferSize(W, H, px);
  drawn = null;
}

/** Release the full-screen colour and depth buffers while the stage is empty. */
function release() {
  size = '';
  renderer.setDrawingBufferSize(1, 1, 1);
}

/** The slow beginnings that cannot be done in the background, for a moment when nobody is looking. Loading this module
 *  is the first of them: it opens the graphics card. */
export function warm() {
  resize(innerWidth, innerHeight);
  air.step(0);
  release();
}

/** `spots` maps a solid's key to the figure that holds its place now; `beat` holds the live signals of a song. */
export function sync(dt, spots, glow, beat) {
  if (!solids.size && !spots.size) return;
  const W = innerWidth;
  const H = innerHeight;
  for (const [id, f] of spots) {
    const old = solids.get(id);
    if (!old || (old.failed && old.figure !== f) || (old.rig && old.figure !== f)) {
      old?.dispose();
      solids.set(id, new Solid(id, f));
    }
  }
  if (!lost) air.step(dt);
  let top = null; // it stands in front of the layer that holds it, and behind the words of the layers above
  const show = [];
  for (const [id, s] of solids) {
    const f = spots.get(id);
    if (!f && !s.absent) gestures.forget(s);
    s.absent = !f;
    if (f) {
      s.hold(f);
      const r = f.getBoundingClientRect();
      const was = s.spot;
      s.spot = { x: r.left, y: r.top, w: r.width, h: r.height };
      if (!r.width || !r.height) {
        s.spot = was;
        if (!was) continue;
      }
      const layer = f.closest('.layer');
      if (layer && (!top || top.compareDocumentPosition(layer) & Node.DOCUMENT_POSITION_FOLLOWING)) top = layer;
    }
    s.here = f ? Math.min(1, s.here + dt * 2.2) : s.here - dt * 1.8;
    if (s.here <= 0 || (!f && !s.ready)) {
      s.dispose();
      solids.delete(id);
      continue;
    }
    if (f && !s.begun && !lost && !s.failed) {
      const calm = s.rig || settled(s, f);
      if (s.body && (calm || (s.waited += dt) > 2)) {
        try { s.begin(); } catch (e) { s.fail(e); }
      }
    }
    if (!s.ready || lost) continue;
    s.step(dt, W, H, beat);
    show.push(s);
  }
  if (top && top.nextElementSibling !== canvas) {
    top.after(canvas);
    drawn = null;
  }
  if (solids.size) resize(W, H);
  else release();
  const now = [air.version * 9];
  for (const s of show) s.sign(now);
  still = !drawn || drawn.length !== now.length || now.some((v, i) => Math.abs(v - drawn[i]) > 0.04) ? 0 : still + 1;
  if (still < 3) { // the last picture stays for minutes: it is drawn again, for a busy GPU may lose a frame
    renderer.clear();
    show.forEach((s, i) => {
      if (i) renderer.clearDepth();
      try {
        s.draw(W, H);
        if (!s.figure.classList.contains('solid')) { // only a drawn object takes the place of its poster
          s.figure.classList.add('solid');
          s.figure.dispatchEvent(new Event('solid'));
        }
      } catch (e) {
        s.fail(e);
      }
    });
    drawn = now;
    draws++;
  }
  canvas.style.visibility = show.some((s) => s.ready) ? 'visible' : 'hidden';
  placeTags(dt, W, H);
}

// ------------------------------------------------------------------ the finger

const gestures = new Gestures();
const hit = (e) => {
  if (lost || e.target.closest?.('button, a, input, [data-say], #solid-credits, #question, #sheet, #cards, #player')) return;
  const figure = e.target.closest?.('[data-material$=".glb"], figure[data-assembly]');
  let enlarged;
  for (const s of solids.values()) {
    if (!s.ready || s.absent) continue;
    if (s.figure === figure) return s;
    if (!s.rig && s.zoom > 1.1 && Math.hypot(e.clientX - s.x, e.clientY - s.y) < s.s * 0.95) enlarged = s;
  }
  return enlarged;
};
addEventListener('pointerdown', (e) => {
  if (e.button !== 0) return;
  const s = hit(e);
  if (!s || !gestures.down(s, e)) return;
  s.figure.setPointerCapture(e.pointerId);
  e.preventDefault();
  e.stopPropagation();
}, true);
addEventListener('pointermove', (e) => {
  if (gestures.move(e)) e.stopPropagation();
}, true);
for (const event of ['pointerup', 'pointercancel', 'lostpointercapture']) {
  addEventListener(event, (e) => {
    if (gestures.up(e)) e.stopPropagation();
  }, true);
}
addEventListener('blur', () => gestures.clear());

const round = (v, n = 2) => (v == null ? v : +v.toFixed(n));
export const state = () => [...solids.values()].map((s) => ({
  id: s.id, ready: !!s.ready, failed: !!s.failed, form: round(s.form), here: round(s.here), yaw: round(s.yaw), pitch: round(s.pitch), zoom: round(s.zoom), front: [round(s.front.yaw), round(s.front.pitch)], fit: round(s.fit),
  at: s.x == null ? null : [s.x, s.y, s.s].map((v) => Math.round(v)), draws, tags: s.tags.map((t) => ({ text: t.text, alpha: round(t.alpha), at: [Math.round(t.x), Math.round(t.y)] })),
  ...(s.rig ? { part: s.rig.active, phase: round(s.rig.phase) } : {}),
}));
