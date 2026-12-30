// PW=<playwright> node tools/stage/simready_posters.mjs. One verified GLB at a time (u32le size, bytes), one JSON line back.
// The producer owns IDs, deadlines, read-back and publication. No files, URLs or asset names on this pipe.
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { mkdtempSync, readFileSync, rmSync, statfsSync } from 'node:fs';
import { createRequire } from 'node:module';
import { crc32, deflateSync } from 'node:zlib';

const SIZE = 512;
const MAX_GLB = 41_733_732;
const ORIGIN = 'https://poster.invalid/'; // intercepted in memory, never a server

/** Allow only Stage's import graph, including the two utilities imported by GLTFLoader. */
function modules() {
  const files = new Map();
  const hash = createHash('sha256');
  for (const name of [
    'three.module.js', 'three.core.js', 'jsm/loaders/GLTFLoader.js', 'jsm/libs/meshopt_decoder.module.js',
    'jsm/utils/BufferGeometryUtils.js', 'jsm/utils/SkeletonUtils.js', 'jsm/environments/RoomEnvironment.js',
  ]) {
    const body = readFileSync(new URL(`../../backend/stage/web/vendor/${name}`, import.meta.url));
    hash.update(name).update('\0').update(body).update('\0');
    files.set(`${ORIGIN}vendor/${name}`, { body, contentType: 'text/javascript' });
  }
  // Stage at 7d835b28096b94eb7d343b715ad53d18f44c3bf4
  if (hash.digest('hex') !== '2e71c4429661a9d4baf4188de3cf7d3c2f5d9a6b46f39d9605f7fa631c10a1b6') throw new Error('Stage vendor mismatch');
  files.set(ORIGIN, {
    contentType: 'text/html',
    headers: { 'Content-Security-Policy': "default-src 'none'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; connect-src blob: data:; img-src blob: data:" },
    body: '<!doctype html><link rel="icon" href="data:,"><script type="importmap">{"imports":{"three":"./vendor/three.module.js","three/addons/":"./vendor/jsm/"}}</script>',
  });
  return files;
}

/** Runs inside the private page. Keep the room, lens and GPU, never the model, between requests. */
async function studio(size) {
  const THREE = await import('three');
  const { GLTFLoader } = await import('three/addons/loaders/GLTFLoader.js');
  const { MeshoptDecoder } = await import('three/addons/libs/meshopt_decoder.module.js');
  const { RoomEnvironment } = await import('three/addons/environments/RoomEnvironment.js');
  if (!MeshoptDecoder.supported) throw new Error('poster:meshopt');
  await MeshoptDecoder.ready;

  const renderer = new THREE.WebGLRenderer({ alpha: true, antialias: true, powerPreference: 'high-performance' });
  const gl = renderer.getContext();
  const info = gl.getExtension('WEBGL_debug_renderer_info');
  const gpu = info && gl.getParameter(info.UNMASKED_RENDERER_WEBGL);
  if (!(gl instanceof WebGL2RenderingContext) || !/NVIDIA/i.test(gpu) || /SwiftShader|llvmpipe/i.test(gpu)) throw new Error('poster:gpu');
  renderer.debug.onShaderError = () => { throw new Error('poster:shader'); };
  renderer.setSize(size, size, false);
  renderer.setClearColor(0, 0);
  renderer.toneMapping = THREE.NeutralToneMapping;
  const scene = new THREE.Scene();
  const room = new RoomEnvironment();
  const maker = new THREE.PMREMGenerator(renderer);
  const light = maker.fromScene(room, 0.04);
  scene.environment = light.texture;
  room.traverse((o) => { if (o.isInstancedMesh) o.dispose(); });
  room.dispose();
  maker.dispose();
  const key = new THREE.DirectionalLight('#ffffff', 0.7);
  key.position.set(-1.2, 2.2, 2.6);
  const turn = new THREE.Group();
  turn.rotation.set(0.12, -0.5, 0); // solids.js STAND: pitch, yaw, roll
  scene.add(key, turn);
  const distance = 1 / Math.sin(13 * Math.PI / 180);
  const camera = new THREE.PerspectiveCamera(26, 1, distance - 1.8, distance + 1.8);
  camera.position.z = distance;
  camera.updateMatrixWorld();
  const pixels = new Uint8Array(size * size * 4);

  /** Measure actual referenced vertices, including instances, in the first pose. No sampled corners or accessor min/max. */
  function fit(model) {
    model.updateMatrixWorld(true);
    const parts = [];
    model.traverseVisible((o) => {
      if (o.isLight) o.visible = false;
      if (!o.geometry) return;
      o.frustumCulled = false;
      if (o.isMesh && !o.geometry.attributes.normal) o.geometry.computeVertexNormals();
      if (o.isSkinnedMesh) o.skeleton.update();
      parts.push(o);
    });
    const point = new THREE.Vector3();
    const world = new THREE.Matrix4();
    function visit(take) {
      for (const part of parts) {
        const { index, attributes } = part.geometry;
        const count = (index ?? attributes.position).count;
        const instances = part.isInstancedMesh ? part.count : 1;
        for (let j = 0; j < instances; j++) {
          if (part.isInstancedMesh) {
            part.getMatrixAt(j, world);
            world.premultiply(part.matrixWorld);
          } else world.copy(part.matrixWorld);
          for (let i = 0; i < count; i++) {
            const k = index ? index.getX(i) : i;
            if (part.isMesh) part.getVertexPosition(k, point);
            else point.fromBufferAttribute(attributes.position, k);
            take(point.applyMatrix4(world));
          }
        }
      }
    }
    const box = new THREE.Box3();
    visit((v) => box.expandByPoint(v));
    const center = box.getCenter(new THREE.Vector3());
    let radius2 = 0;
    visit((v) => { radius2 = Math.max(radius2, v.distanceToSquared(center)); });
    if (!(radius2 > 0 && Number.isFinite(radius2))) throw new Error('poster:geometry');
    model.position.sub(center);
    turn.scale.setScalar(1 / Math.sqrt(radius2));
    turn.add(model);
    turn.updateMatrixWorld(true);

    // Preserve Stage perspective. Zoom and shift the *projected* rectangle to leave 5% on either side.
    camera.zoom = 1;
    camera.clearViewOffset();
    box.makeEmpty();
    visit((v) => box.expandByPoint(v.project(camera)));
    const { min, max } = box;
    const span = Math.max(max.x - min.x, max.y - min.y);
    if (!(span > 0 && Number.isFinite(span) && min.z > -1 && max.z < 1)) throw new Error('poster:projection');
    camera.zoom = 1.8 / span;
    const scale = camera.zoom * size / 4;
    camera.setViewOffset(size, size, (min.x + max.x) * scale, -(min.y + max.y) * scale, size, size);
  }

  function release(gltf) {
    turn.clear();
    renderer.renderLists.dispose();
    const resources = new Set();
    for (const root of gltf.scenes) root.traverse((o) => {
      if (o.geometry) resources.add(o.geometry);
      if (o.skeleton) resources.add(o.skeleton);
      if (o.isInstancedMesh) resources.add(o);
      if (!o.material) return;
      for (const m of [o.material].flat()) {
        if (resources.has(m)) continue;
        resources.add(m);
        for (const t of Object.values(m)) if (t?.isTexture) resources.add(t);
      }
    });
    for (const resource of resources) resource.dispose();
  }

  async function draw(bytes) {
    const sha256 = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)).toHex();
    const manager = new THREE.LoadingManager();
    const embedded = (url) => typeof url === 'string' && /^data:(?:image\/(?:png|jpeg|webp|avif)|application\/(?:octet-stream|gltf-buffer));base64,/i.test(url);
    let failed = false;
    manager.onError = () => { failed = true; }; // GLTFLoader otherwise tolerates a missing texture
    manager.setURLModifier((url) => {
      if (url.startsWith(`blob:${location.origin}/`) || embedded(url)) return url;
      failed = true;
      throw new Error('poster:external');
    });
    const loader = new GLTFLoader(manager).setMeshoptDecoder(MeshoptDecoder);
    const bitmaps = new Set();
    let finished = false;
    loader.register(({ json, textureLoader }) => {
      // Runs before GLTFParser resolves any dependencies. Only the loader may create blob URLs.
      for (const group of [json.buffers, json.images]) {
        for (const entry of group ?? []) if ('uri' in entry && !embedded(entry.uri)) throw new Error('poster:external');
      }
      // Record at decode, not just on the final materials: clones can share a bitmap and maps can be discarded.
      const load = textureLoader.load.bind(textureLoader);
      textureLoader.load = (url, done, ...rest) => load(url, (bitmap) => {
        if (finished) return bitmap.close(); // decoding may outlive a failed sibling dependency
        bitmaps.add(bitmap);
        done(bitmap);
      }, ...rest);
      return { name: 'poster' };
    });
    let gltf;
    try {
      gltf = await loader.parseAsync(bytes.buffer, '');
      if (failed) throw new Error('poster:texture');
      if (gltf.animations.length) {
        const mixer = new THREE.AnimationMixer(gltf.scene);
        mixer.clipAction(gltf.animations[0]).play();
        mixer.setTime(0);
      }
      fit(gltf.scene);
      if (gl.drawingBufferWidth !== size || gl.drawingBufferHeight !== size || !gl.getContextAttributes()?.alpha) throw new Error('poster:canvas');
      renderer.render(scene, camera); // autoClear includes transparent colour and depth on every draw
      gl.readPixels(0, 0, size, size, gl.RGBA, gl.UNSIGNED_BYTE, pixels); // synchronous, before the drawing buffer goes away
      if (gl.isContextLost() || gl.getError() !== gl.NO_ERROR || !renderer.info.render.triangles) throw new Error('poster:draw');
      return { sha256, pixels: pixels.toBase64(), renderer: gpu };
    } finally {
      finished = true;
      if (!gltf) manager.abort();
      for (const bitmap of bitmaps) bitmap.close();
      if (gltf) release(gltf);
    }
  }
  window.studio = { draw, dispose() {
    light.dispose();
    scene.dispose();
    renderer.dispose();
    renderer.forceContextLoss();
  } };
}

function chunk(type, data) {
  const out = Buffer.allocUnsafe(12 + data.length);
  out.writeUInt32BE(data.length);
  out.write(type, 4);
  data.copy(out, 8);
  out.writeUInt32BE(crc32(out.subarray(4, -4)), out.length - 4);
  return out;
}

const header = Buffer.alloc(13);
header.writeUInt32BE(SIZE, 0);
header.writeUInt32BE(SIZE, 4);
header.set([8, 6], 8); // 8-bit RGBA, noninterlaced
const ihdr = chunk('IHDR', header);
const end = chunk('IEND', Buffer.alloc(0));
const stride = SIZE * 4;
const rows = Buffer.alloc((stride + 1) * SIZE); // one zero filter byte before each row

/** WebGL reads bottom-up premultiplied RGBA. Hash exactly the straight, top-down bytes fed to PNG, without filters. */
function encode({ sha256, pixels, renderer }) {
  const raw = Buffer.from(pixels, 'base64');
  if (raw.length !== stride * SIZE) throw new Error('poster:readback');
  const hash = createHash('sha256');
  let l = SIZE, t = SIZE, r = 0, b = 0, visible = 0;
  for (let y = 0; y < SIZE; y++) {
    const start = (SIZE - 1 - y) * stride;
    const row = raw.subarray(start, start + stride);
    for (let x = 0; x < SIZE; x++) {
      const i = x * 4;
      const a = row[i + 3];
      if (a === 0) continue;
      if (a < 255) for (let c = i; c < i + 3; c++) row[c] = Math.min(255, Math.round(row[c] * 255 / a));
      if (a >= 16) visible++;
      l = Math.min(l, x); t = Math.min(t, y); r = Math.max(r, x + 1); b = Math.max(b, y + 1);
    }
    hash.update(row);
    row.copy(rows, (stride + 1) * y + 1);
  }
  if (visible < 64 || Math.max(r - l, b - t) < SIZE / 2) throw new Error('poster:blank');
  if (Math.min(l, t, SIZE - r, SIZE - b) < 8) throw new Error('poster:clipped');
  const rgba_sha256 = hash.digest('hex');
  const png = Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'), ihdr, chunk('IDAT', deflateSync(rows)), end]);
  return { sha256, rgba_sha256, png: png.toString('base64'), bounds: [l, t, r, b], renderer };
}

/** Do not read ahead into another model or let an invalid length allocate unbounded memory. */
async function* requests() {
  const prefix = Buffer.allocUnsafe(4);
  let into = prefix, used = 0;
  for await (const block of process.stdin) {
    for (let offset = 0; offset < block.length;) {
      const n = block.copy(into, used, offset);
      offset += n;
      used += n;
      if (used < into.length) continue;
      used = 0;
      if (into === prefix) {
        const length = prefix.readUInt32LE();
        if (length > MAX_GLB) { yield null; return; }
        if (!length) yield null;
        else into = Buffer.allocUnsafe(length);
      } else {
        yield into;
        into = prefix;
      }
    }
  }
  if (used || into !== prefix) yield null;
}

async function render(page, glb) {
  // Keep individual Playwright messages small even for the 42 MB office.
  const input = await page.evaluateHandle((n) => new Uint8Array(n), glb.length);
  try {
    const step = 3 * 1024 * 1024;
    for (let i = 0; i < glb.length; i += step) {
      await input.evaluate((bytes, [offset, text]) => bytes.subarray(offset).setFromBase64(text), [i, glb.toString('base64', i, i + step)]);
    }
    return encode(await input.evaluate((bytes) => window.studio.draw(bytes)));
  } finally {
    await input.dispose();
  }
}

async function run(tmp) {
  process.env.TMPDIR = tmp; // Playwright's disposable profile and artifacts, as well as Chromium's own caches, stay in RAM
  const { chromium } = createRequire(import.meta.url)(process.env.PW ?? 'playwright');
  const files = modules();
  const browser = await chromium.launch({
    channel: 'chromium', executablePath: process.env.CHROMIUM_PATH, headless: true,
    env: { HOME: tmp, TMPDIR: tmp, PATH: process.env.PATH, LANG: 'C.UTF-8', __GL_SHADER_DISK_CACHE: '0' },
    args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization', '--mute-audio',
      '--disable-gpu-shader-disk-cache', '--disable-background-networking', '--host-resolver-rules=MAP * ~NOTFOUND'],
  });
  let page, count;
  async function poster(glb) {
    try {
      if (!glb || glb.length < 20 || glb.readUInt32LE() !== 0x46546c67 || glb.readUInt32LE(4) !== 2 || glb.readUInt32LE(8) !== glb.length) throw new Error('poster:glb');
      if (!page) {
        page = await browser.newPage({ offline: true, serviceWorkers: 'block', acceptDownloads: false, viewport: { width: SIZE, height: SIZE } });
        await page.route('**/*', (route) => {
          const file = files.get(route.request().url());
          return file ? route.fulfill(file) : route.abort('blockedbyclient');
        });
        await page.goto(ORIGIN);
        await page.evaluate(studio, SIZE);
        count = 0;
      }
      const result = await render(page, glb);
      if (++count === 80) {
        await page.evaluate(() => window.studio.dispose());
        await page.close(); // browser.newPage owns its own incognito context, including the decoder's WASM heap
        page = null;
      }
      return result;
    } catch (error) {
      if (page) await page.close(); // never reuse a partially loaded scene or a lost context
      page = null;
      return { error: /poster:([a-z-]+)/.exec(error.message)?.[1] ?? 'render' };
    }
  }
  try {
    for await (const glb of requests()) {
      let result = await poster(glb);
      // A blank readback can be transient. Redraw once in a fresh context, with identical inputs and checks.
      if (result.error === 'blank') result = await poster(glb);
      if (!process.stdout.write(`${JSON.stringify(result)}\n`)) await once(process.stdout, 'drain');
    }
    if (page) await page.evaluate(() => window.studio.dispose());
  } finally {
    await browser.close();
  }
}

if (statfsSync('/dev/shm').type !== 0x01021994) throw new Error('tmpfs required');
const tmp = mkdtempSync('/dev/shm/simready-');
try {
  await run(tmp);
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
