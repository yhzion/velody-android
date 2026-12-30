// S9. Run in a fresh private capture, with SIMREADY_OUT an empty directory on RAM storage.
// CUE_DATA=$run/data SIMREADY_OUT=$run/out node tools/stage/simreadytest.mjs   (empty fixture; WEB can name another web tree)
// For real media, instead set SIMREADY_URL to the controller's isolated loopback origin, PW and CHROMIUM_PATH,
// and SIMREADY_CASES to a JSON array of {asset,stem,glb:{bytes,sha256},png:{bytes,sha256},cue} from native lookup.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { lstatSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { setTimeout as delay } from 'node:timers/promises';
import { GPU, room } from './room.mjs';

const { SIMREADY_URL: url, SIMREADY_CASES: input, SIMREADY_OUT: out } = process.env;
const mode = url ? 'isolated' : 'fixture';
const sha = (data) => createHash('sha256').update(data).digest('hex');
const member = (data) => ({ bytes: data.length, sha256: sha(data) });
const key = (asset, glb, png) => `3d-${sha(['simready-v1', asset, glb.sha256, png.sha256].join('\0')).slice(0, 12)}`;
const credit = (asset) => `${asset}
NVIDIA Corporation — SimReady Assets
https://huggingface.co/datasets/nvidia/simready-assets/tree/c87614185fef57102b9c9dc1d44b5fa7a2a5d844/${asset}
CodePawl GLB conversion and optimization
https://huggingface.co/datasets/codepawl/simready-glb/blob/c8164c030c555b1fac02f4c4eebecb28e028d4d4/glb/${asset}.glb
Poster rendering by Velody
CC BY 4.0
https://creativecommons.org/licenses/by/4.0/
`;
const thing = (stem) => ({ type: 'cue', stream: 's9', xml: `<cue id="thing" layer="art" place=".10 .18 .80 .56"><figure data-material="${stem}.glb"></figure></cue>` });
const cue = (p, m) => p.evaluate((m) => {
  __stage.handle({ type: 'moment' });
  __stage.handle({ type: 'stream', id: m.stream, state: 'start' });
  __stage.handle(m);
  __stage.handle({ type: 'stream', id: m.stream, state: 'end' });
}, m);
const shot = (p, name) => p.screenshot({ path: `${out}/${name}.png`, scale: 'css' });
const button = (p) => p.getByRole('button', { name: 'Credits', exact: true });
const state = (p) => p.evaluate(() => window.__stage?.solids);
async function until(p, name, check) {
  for (const end = Date.now() + 30000; Date.now() < end; ) {
    const result = await p.evaluate(check);
    if (result) return result;
    await delay(40); // Stage CSP disallows waitForFunction
  }
  assert.fail(`${name}: ${JSON.stringify(await state(p))}`);
}

// A textured asymmetric box and a cutout, built in memory. Never a substitute for the native media run.
async function box(p) {
  const { vertices, uv, image } = await p.evaluate(async () => {
    const { BoxGeometry } = await import('three');
    const { position, uv } = new BoxGeometry(2, 1, 0.5).toNonIndexed().attributes;
    const c = Object.assign(document.createElement('canvas'), { width: 512, height: 512 });
    const g = c.getContext('2d');
    g.fillStyle = '#4ac2fe';
    g.fillRect(36, 126, 440, 260);
    g.fillStyle = '#ffc048';
    g.fillRect(96, 162, 65, 185);
    return { vertices: [...position.array], uv: [...uv.array], image: c.toDataURL() };
  });
  const positions = Buffer.from(new Float32Array(vertices).buffer);
  const bin = Buffer.concat([positions, Buffer.from(new Float32Array(uv).buffer)]);
  const json = JSON.stringify({
    asset: { version: '2.0' }, scene: 0, scenes: [{ nodes: [0] }], nodes: [{ mesh: 0 }],
    meshes: [{ primitives: [{ attributes: { POSITION: 0, TEXCOORD_0: 1 }, material: 0 }] }],
    images: [{ uri: image }], textures: [{ source: 0 }], materials: [{ pbrMetallicRoughness: { baseColorTexture: { index: 0 }, metallicFactor: 0 } }],
    buffers: [{ byteLength: bin.length }], bufferViews: [{ buffer: 0, byteLength: positions.length }, { buffer: 0, byteOffset: positions.length, byteLength: bin.length - positions.length }],
    accessors: [{ bufferView: 0, componentType: 5126, type: 'VEC3', count: vertices.length / 3, min: [-1, -0.5, -0.25], max: [1, 0.5, 0.25] },
      { bufferView: 1, componentType: 5126, type: 'VEC2', count: uv.length / 2 }],
  });
  const doc = Buffer.from(json.padEnd(Math.ceil(json.length / 4) * 4));
  const words = (...values) => Buffer.from(new Uint32Array(values).buffer);
  const glb = Buffer.concat([words(0x46546c67, 2, 28 + doc.length + bin.length, doc.length, 0x4e4f534a), doc, words(bin.length, 0x004e4942), bin]);
  const png = Buffer.from(image.split(',')[1], 'base64');
  const asset = 'Fixture_Box';
  const stem = key(asset, member(glb), member(png));
  return { glb, png, example: { asset, stem, glb: member(glb), png: member(png), cue: thing(stem) } };
}

function init(noGL) {
  window.WebSocket = class { readyState = 0; }; // replay only; never register as a device
  window.messages = [];
  window.velodyNative = { postMessage: (m) => messages.push(JSON.parse(m)) };
  if (noGL) {
    const get = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function (type, ...args) {
      return type.includes('webgl') ? null : get.call(this, type, ...args);
    };
  }
}

// Read the very response the loader got. CDP's retained-body limit is smaller than the largest GLB.
async function observe() {
  const { Scene } = await import('three');
  const fetch = window.fetch;
  window.models = [];
  window.fetch = async (...args) => {
    const r = await fetch(...args);
    if (r.ok && r.url.endsWith('.glb')) {
      models.push(r.clone().arrayBuffer().then(async (data) => {
        const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', data));
        return { bytes: data.byteLength, sha256: [...digest].map((b) => b.toString(16).padStart(2, '0')).join('') };
      }));
    }
    return r;
  };
  const after = Scene.prototype.onAfterRender;
  window.frames3d = [];
  let before;
  Scene.prototype.onAfterRender = function (renderer, ...args) {
    after.call(this, renderer, ...args);
    const c = renderer.domElement;
    if (window.captureBelow == null || c.id !== 'solids' || renderer.getRenderTarget()) return;
    const [s] = __stage.solids;
    const turn = this.children.find((o) => o.isGroup);
    if (!turn || turn.rotation.y >= captureBelow || s.form !== 1 || this.children.some((o) => o.isMesh)) return;
    window.captureBelow = null;
    const { width, height } = c;
    // Read the actual framebuffer before the browser composites the non-preserved canvas. Copying the
    // canvas with drawImage can resolve to an empty surface. WebGL's first scanline is the bottom one.
    const gl = renderer.getContext();
    const bytes = new Uint8Array(width * height * 4);
    gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, bytes);
    const stride = width * 4;
    const d = new Uint8ClampedArray(bytes.length);
    for (let y = 0; y < height; y++) d.set(bytes.subarray(y * stride, (y + 1) * stride), (height - y - 1) * stride);
    let pixels = 0, changed = 0, l = width, t = height, r = -1, b = -1;
    for (let y = 0, i = 0; y < height; y++) for (let x = 0; x < width; x++, i += 4) {
      if (d[i + 3] < 128) continue; // exclude the floor glow and shadow
      pixels++;
      if (before && (before[i + 3] < 128 || Math.abs(before[i] - d[i]) + Math.abs(before[i + 1] - d[i + 1]) + Math.abs(before[i + 2] - d[i + 2]) > 15)) changed++;
      l = Math.min(l, x); r = Math.max(r, x); t = Math.min(t, y); b = Math.max(b, y);
    }
    before = before ? null : d;
    const copy = Object.assign(document.createElement('canvas'), { width, height });
    copy.getContext('2d').putImageData(new ImageData(d, width, height), 0, 0);
    frames3d.push({ id: s.id, yaw: turn.rotation.y, pitch: turn.rotation.x, pixels, changed, bounds: [l, t, r, b], width, height,
      error: gl.getError(), png: copy.toDataURL().split(',')[1] });
  };
  const gl = document.getElementById('solids').getContext('webgl2');
  return gl.getParameter(gl.getExtension('WEBGL_debug_renderer_info').UNMASKED_RENDERER_WEBGL);
}

async function drag(p, stem, name) {
  const [s] = await state(p);
  assert.equal(s.id, `${stem}.glb`);
  const [x, y, radius] = s.at;
  const at = await p.evaluate(([x, y]) => document.elementFromPoint(x, y)?.closest('[data-material]')?.dataset.material, [x, y]);
  assert.equal(at, s.id, 'actual touch target at model centre');
  const cdp = await p.context().newCDPSession(p);
  const touch = (type, dx) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: dx == null ? [] : [{ x: x - dx, y }] });
  await touch('touchStart', 0);
  const start = (await state(p))[0].yaw;
  await p.evaluate((yaw) => { window.captureBelow = yaw - 0.025; }, start);
  await touch('touchMove', 10);
  await touch('touchMove', 22);
  const { yaw } = await until(p, 'first formed GL draw under the finger', () => frames3d.length && { yaw: frames3d[0].yaw });
  await p.evaluate((yaw) => { window.captureBelow = yaw - 0.3; }, yaw);
  await touch('touchMove', Math.min(x - 8, 22 + radius * 0.57));
  await until(p, 'rotation under a drag, against the automatic tour', () => frames3d.length === 2);
  await touch('touchEnd');
  const views = await p.evaluate(() => frames3d);
  for (const [i, view] of views.entries()) {
    const data = Buffer.from(view.png, 'base64');
    delete view.png;
    view.file = `${name}-gl-${i}.png`;
    view.sha256 = sha(data);
    writeFileSync(`${out}/${view.file}`, data);
    assert.equal(view.id, s.id);
    assert.equal(view.error, 0, 'WebGL error');
    assert.ok(view.pixels > 100 && view.pixels < view.width * view.height, `${view.file}: expected nonblank formed pixels, got ${view.pixels} at ${view.yaw}`);
    assert.ok(view.bounds[2] - view.bounds[0] > 10 && view.bounds[3] - view.bounds[1] > 10, 'visible subject');
  }
  assert.ok(views[0].yaw - views[1].yaw > 0.3 && views[1].changed > 100, 'gesture changes both yaw and rendered pixels');
  return views;
}

async function disclose(p, asset, name) {
  const trigger = button(p);
  await trigger.waitFor({ state: 'visible', timeout: 2500 }).catch(() => assert.fail(`${name}: expected visible Credits, got none`));
  assert.equal(await trigger.getAttribute('aria-expanded'), 'false');
  await trigger.tap();
  const notes = p.getByRole('region', { name: '3D object credits' });
  assert.equal(await trigger.getAttribute('aria-expanded'), 'true');
  assert.ok(await notes.isVisible());
  assert.equal(await notes.textContent(), credit(asset), 'exact pinned asset URLs and notices');
  const size = await notes.evaluate((e) => {
    const r = e.getBoundingClientRect();
    const visible = e.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && e.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
    return { visible, x: r.x, y: r.y, width: r.width, height: r.height, font: parseFloat(getComputedStyle(e).fontSize),
      fits: e.scrollWidth <= e.clientWidth && r.left >= 0 && r.top >= 44 && r.right <= innerWidth && r.bottom <= innerHeight - 104,
      scroll: e.scrollHeight > e.clientHeight, text: e.innerText.trim(), links: e.querySelectorAll('a,img,iframe').length };
  });
  assert.ok(size.visible && size.fits && size.font >= 14 && size.height > 100 && !size.links, JSON.stringify(size));
  assert.equal(size.text, credit(asset).trim());
  await shot(p, `${name}-credits`);
  await trigger.focus();
  await p.keyboard.press('Tab');
  assert.ok(await notes.evaluate((e) => document.activeElement === e));
  if (size.scroll) {
    await p.keyboard.press('End');
    await until(p, 'end of credits reachable', () => {
      const e = document.activeElement;
      return e.scrollTop > 0 && e.scrollTop + e.clientHeight >= e.scrollHeight - 1;
    });
    await shot(p, `${name}-end`);
  }
  await p.keyboard.press('Escape');
  assert.ok(await trigger.evaluate((e) => document.activeElement === e));
  await p.keyboard.press('Enter');
  assert.ok(await notes.isVisible());
  await trigger.click();
  assert.ok(!await notes.isVisible());
  return size;
}

async function poster(p, stem) {
  const image = await until(p, 'visible fallback poster', () => {
    const img = document.querySelector('[data-material$=".glb"] > img');
    if (!img?.complete || !img.naturalWidth || !img.checkVisibility({ opacityProperty: true, visibilityProperty: true }) || +getComputedStyle(img).opacity < 0.99) return;
    const r = img.getBoundingClientRect();
    const g = new OffscreenCanvas(512, 512).getContext('2d');
    g.drawImage(img, 0, 0);
    const d = g.getImageData(0, 0, 512, 512).data;
    let pixels = 0;
    for (let i = 3; i < d.length; i += 4) if (d[i] > 0) pixels++;
    return { src: new URL(img.currentSrc).pathname, natural: [img.naturalWidth, img.naturalHeight], width: r.width, height: r.height, pixels,
      hit: img.parentElement.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)) };
  });
  assert.deepEqual(image.natural, [512, 512]);
  assert.equal(image.src, `/media/materials/${stem}.png`);
  assert.ok(image.hit && image.width > 32 && image.height > 32 && image.pixels > 100 && image.pixels < 512 * 512);
  assert.ok(!await p.locator('#solids').isVisible() && !await p.locator('[data-material].solid').count(), 'poster is not a model');
  return image;
}

// Each trial uses a cold page. In isolated mode positive responses always come directly from the controller's Stage.
async function trial(host, viewport, row, fault, check) {
  const { asset, stem } = row;
  const p = await host.browser.newPage({ viewport, deviceScaleFactor: 2, hasTouch: true, serviceWorkers: 'block' });
  const errors = [], credits = [], notices = [], responses = [], paths = [];
  const attempts = [];
  p.on('pageerror', (e) => errors.push(e.message));
  p.on('response', (r) => {
    const path = new URL(r.url()).pathname;
    if (path.startsWith('/simready/credit/')) {
      credits.push(path);
      if (r.status() === 200) notices.push(r.text().catch(() => null));
    }
    if (path === `/media/materials/${stem}.png` && r.ok()) responses.push(r.body().then(member, () => null));
  });
  await p.route('**/*', (route) => {
    const req = route.request();
    const u = new URL(req.url());
    if (u.protocol === 'data:') return route.continue();
    if (u.origin !== host.origin || req.method() !== 'GET') {
      errors.push('nonlocal or non-GET request');
      return route.abort();
    }
    const path = u.pathname;
    if (path.startsWith('/media/materials/')) {
      paths.push(path);
      const ext = path.split('.').pop();
      if (fault === ext || fault === 'both') return route.fulfill({ status: 404 });
      if (host.fixture) return route.fulfill({ body: host.fixture[ext], contentType: ext === 'png' ? 'image/png' : 'model/gltf-binary' });
    }
    if (host.fixture && path.startsWith('/simready/credit/')) {
      attempts.push(performance.now());
      if (fault === 'retry' && attempts.length === 1) return route.abort('failed');
      if (fault === 'outage' || fault === 'retired' || (fault === 'retry' && attempts.length === 2)) return route.fulfill({ status: 503 });
      if (fault === 'legacy') return route.fulfill({ status: 204 });
      if (fault === 'old') return route.fulfill({ status: 404 });
      if (fault === 'html') return route.fulfill({ contentType: 'text/html', body: credit(asset) });
      const id = path === `/simready/credit/${stem}.txt` ? asset : 'Previous';
      return route.fulfill({ contentType: 'text/plain; charset=utf-8', body: credit(id) });
    }
    return route.continue();
  });
  try {
    await p.addInitScript(init, fault === 'noGL');
    const page = await p.goto(`${host.origin}/?app=1`);
    assert.equal(page.status(), 200);
    await until(p, 'Stage ready', () => window.__stage && messages.some((m) => m.type === 'ready'));
    const renderer = fault === 'noGL' ? null : await p.evaluate(observe);
    if (fault !== 'noGL') assert.match(renderer, /NVIDIA/);
    const result = await check(p);
    assert.deepEqual(errors, []);
    const expected = `/simready/credit/${stem}.txt`;
    const wanted = /^3d-[a-f0-9]{12}$/.test(stem) ? [expected] : [];
    if (fault === 'late') wanted.unshift('/simready/credit/3d-000000000001.txt');
    if (fault === 'retry' || fault === 'outage') {
      assert.equal(attempts.length, 3, 'initial credit request and two retries only');
      assert.ok(attempts[1] - attempts[0] >= 400 && attempts[2] - attempts[1] >= 1200, 'credit retries back off');
      wanted.push(expected); // first request has no response on transport failure
      if (fault === 'outage') wanted.push(expected);
    } else if (host.fixture) assert.equal(attempts.length, wanted.length, 'no extra requests after completion or retirement');
    assert.deepEqual(credits, wanted, 'credit responses for the active candidates');
    if (!['legacy', 'old', 'html', 'outage', 'retired'].includes(fault)) assert.equal(await notices.at(-1), credit(asset), 'exact local response');
    for (const ext of ['png', 'glb']) {
      const path = `/media/materials/${stem}.${ext}`;
      assert.equal(paths.includes(path), !(fault === 'noGL' && ext === 'glb'), `${path} requested`);
    }
    if (!['png', 'both'].includes(fault)) {
      assert.ok(responses.length, 'poster HTTP response');
      for (const data of await Promise.all(responses)) assert.deepEqual(data, row.png);
    }
    const loaded = fault === 'noGL' ? [] : await p.evaluate(() => Promise.all(models));
    const expectedModels = ['late', 'tagged'].includes(fault) ? [row.glb, row.glb] : ['glb', 'both', 'noGL'].includes(fault) ? [] : [row.glb];
    assert.deepEqual(loaded, expectedModels, 'decoded the intended GLB bytes');
    return { ...result, renderer, credits, paths, loaded, attempts: host.fixture ? attempts : undefined };
  } finally {
    await p.close();
  }
}

async function formed(p, stem) {
  const s = await until(p, 'formed solid', () => {
    const [s] = __stage.solids;
    return s?.ready && s.form === 1 && document.querySelector('[data-material].solid') && document.getElementById('solids').checkVisibility({ visibilityProperty: true }) && s;
  });
  assert.equal(s.id, `${stem}.glb`);
  assert.equal((await state(p)).length, 1);
}

async function pair(host, viewport, row) {
  const { stem, asset, glb, png } = row;
  const name = `${stem}-${viewport.width}`;
  const model = async (p, label) => {
    await formed(p, stem);
    const views = await drag(p, stem, label);
    await shot(p, label);
    const notice = await disclose(p, asset, label);
    return { views, notice };
  };
  const shown = await trial(host, viewport, row, null, async (p) => {
    await cue(p, row.cue);
    return model(p, `${name}-cue`);
  });
  // Also watch one key-only cue make the whole transition. Hold only the GLB request, not the Stage clock.
  const bare = await trial(host, viewport, row, null, async (p) => {
    const gate = Promise.withResolvers();
    await p.route(`**/media/materials/${stem}.glb`, async (route) => {
      await gate.promise;
      return route.fallback();
    });
    await cue(p, thing(stem));
    const image = await poster(p, stem);
    const flat = await disclose(p, asset, `${name}-key-flat`);
    gate.resolve();
    return { image, flat, ...await model(p, `${name}-key`) };
  });
  const fallback = await trial(host, viewport, row, 'glb', async (p) => {
    await cue(p, row.cue);
    await until(p, 'missing GLB recognized', () => __stage.solids[0]?.failed);
    const image = await poster(p, stem);
    await shot(p, `${name}-poster`);
    return { image, notice: await disclose(p, asset, `${name}-poster`) };
  });
  console.log(`${asset} ${viewport.width}x${viewport.height} ${shown.renderer}: ${shown.views.map((v) => `${v.pixels}px at yaw ${v.yaw.toFixed(2)}`).join(', ')}; 512px poster and both Credits visible`);
  return { ...viewport, asset, stem, glb, png, cueSha256: sha(row.cue.xml), shown, bare, fallback };
}

// Finish both reads *after* replacement. Holding the decoded model rather than the HTTP request also exercises disposal.
async function late(p, row) {
  await p.evaluate(async () => {
    const gate = Promise.withResolvers();
    window.resume = gate.resolve;
    const { GLTFLoader } = await import('three/addons/loaders/GLTFLoader.js');
    const load = GLTFLoader.prototype.loadAsync;
    GLTFLoader.prototype.loadAsync = async function (...args) {
      GLTFLoader.prototype.loadAsync = load;
      const gltf = await load.apply(this, args);
      const mesh = gltf.scene.getObjectByProperty('isMesh', true);
      window.disposals = [];
      for (const object of [mesh.geometry, mesh.material, mesh.material.map]) object.addEventListener('dispose', () => disposals.push(object.type));
      await gate.promise;
      return gltf;
    };
    const text = Response.prototype.text;
    Response.prototype.text = async function () {
      const body = await text.call(this);
      if (this.url.endsWith('3d-000000000001.txt')) {
        window.waiting = true;
        await gate.promise;
        window.returned = true;
      }
      return body;
    };
  });
  await cue(p, thing('3d-000000000001'));
  await until(p, 'old body and credit held', () => window.waiting && window.disposals);
  await cue(p, row.cue);
  await formed(p, row.stem);
  await p.evaluate(() => resume());
  const released = await until(p, 'late geometry, material and texture disposed', () => window.returned && disposals.length === 3 && disposals);
  const notice = await disclose(p, row.asset, 'replacement');
  await p.evaluate(() => __stage.handle({ type: 'moment' }));
  assert.ok(!await button(p).isVisible());
  assert.ok(!await p.getByText(/SimReady Assets/).count(), 'obsolete text removed');
  return { released, notice };
}

// Lose a draw after the poster has acquired a visible tag and the solid has coordinates, but before
// formation ends. The next tag layout must not try to project that tag against a disposed body.
async function taggedFailure(p, { stem, asset }) {
  await p.evaluate(async () => {
    const { Scene } = await import('three');
    const after = Scene.prototype.onAfterRender;
    Scene.prototype.onAfterRender = function (renderer, ...args) {
      after.call(this, renderer, ...args);
      if (renderer.domElement.id !== 'solids' || renderer.getRenderTarget()) return;
      const [s] = __stage.solids;
      if (!s?.at || s.form <= 0 || s.form >= 0.8 || !document.querySelector('.solid-tag:popover-open')) return;
      Scene.prototype.onAfterRender = after;
      const render = renderer.render;
      renderer.render = (scene, ...args) => {
        if (scene !== this) return render.call(renderer, scene, ...args);
        renderer.render = render;
        window.failedDraw = { form: s.form, at: s.at, label: s.tags[0].text };
        throw new Error('fixture draw failed');
      };
    };
  });
  const m = thing(stem);
  m.xml = m.xml.replace('</figure>', '<span data-at="0 0 1">Front</span></figure>');
  await cue(p, m);
  const draw = await until(p, 'draw failed with an active tag', () => __stage.solids[0]?.failed && window.failedDraw);
  assert.equal(draw.label, 'Front');
  const image = await poster(p, stem);
  const [failed] = await state(p);
  assert.equal(failed.at, null);
  assert.deepEqual(failed.tags, []);
  assert.equal(await p.locator('.solid-tag:popover-open').count(), 0, 'no orphaned popover');
  const notice = await disclose(p, asset, 'tagged-fallback');
  await cue(p, thing('guest'));
  await formed(p, 'guest');
  assert.ok(!await button(p).isVisible());
  return { draw, image, notice, views: await drag(p, 'guest', 'after-failure') };
}

async function controls(host, viewport, row) {
  const { asset, stem } = row;
  const noPoster = await trial(host, viewport, row, 'png', async (p) => {
    await cue(p, row.cue);
    await formed(p, stem);
    assert.equal(await p.locator('[data-material] img').count(), 0, 'no broken picture');
    return { views: await drag(p, stem, 'no-poster'), notice: await disclose(p, asset, 'no-poster') };
  });
  const noGL = await trial(host, viewport, row, 'noGL', async (p) => {
    await cue(p, row.cue);
    assert.equal(await state(p), undefined);
    return { image: await poster(p, stem), notice: await disclose(p, asset, 'no-gl') };
  });
  const both = await trial(host, viewport, row, 'both', async (p) => {
    const m = thing(stem);
    m.xml = m.xml.replace('</cue>', '<button data-say="continue">Continue</button></cue>');
    await cue(p, m);
    await until(p, 'both members unavailable', () => __stage.solids[0]?.failed && !document.querySelector('[data-material] img'));
    assert.ok(!await button(p).isVisible() && !await p.locator('#solids').isVisible());
    await p.getByRole('button', { name: 'Continue' }).tap();
    assert.ok(await p.evaluate(() => messages.some((m) => m.type === 'say' && m.text === 'continue')));
    return { continued: true };
  });
  const legacy = [];
  for (const [stem, fault] of [['3d-123456789abc', 'legacy'], ['3d-000000000002', 'old'], ['3d-000000000003', 'html'], ['3d-guest', 'legacy'], ['hero', 'legacy']]) {
    legacy.push(await trial(host, viewport, { ...row, stem }, fault, async (p) => {
      await cue(p, thing(stem));
      await formed(p, stem);
      assert.ok(!await button(p).isVisible(), 'no credit for a legacy item');
      return { stem, fault, views: await drag(p, stem, stem) };
    }));
  }
  const replacement = await trial(host, viewport, row, 'late', (p) => late(p, row));
  const retry = await trial(host, viewport, row, 'retry', async (p) => {
    await cue(p, row.cue);
    await formed(p, stem);
    return { notice: await disclose(p, asset, 'retry') };
  });
  const outage = await trial(host, viewport, row, 'outage', async (p) => {
    await cue(p, row.cue);
    await formed(p, stem);
    await delay(1700); // past another backoff: no rolling retries while this figure stays
    assert.ok(!await button(p).isVisible());
  });
  const retired = await trial(host, viewport, row, 'retired', async (p) => {
    const response = p.waitForResponse((r) => r.url().endsWith(`/credit/${stem}.txt`) && r.status() === 503);
    await cue(p, row.cue);
    await (await response).finished();
    await p.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => {
      __stage.handle({ type: 'moment' });
      resolve();
    })));
    await delay(750); // a retired figure must not try again
    assert.ok(!await button(p).isVisible());
  });
  const tagged = await trial(host, viewport, row, 'tagged', (p) => taggedFailure(p, row));
  return { noPoster, noGL, both, legacy, replacement, retry, outage, retired, tagged };
}

assert.ok(out && !readdirSync(out).length, 'require empty SIMREADY_OUT');
assert.ok(room(), 'GPU headroom required');
const sizes = [{ width: 475, height: 751 }, { width: 821, height: 1088 }];
const proof = { mode, results: [] };
let host, rows;
if (url) {
  assert.match(url, /^http:\/\/127\.0\.0\.1:\d+\/?$/, 'only a controller-provided isolated loopback Stage');
  rows = JSON.parse(readFileSync(input, 'utf8'));
  assert.ok(Array.isArray(rows) && rows.length > 0);
  for (const { asset, stem, glb, png, cue } of rows) {
    assert.match(asset, /^\w[\w-]{0,63}$/);
    assert.equal(stem, key(asset, glb, png));
    assert.ok(cue.type === 'cue' && cue.stream && cue.xml.includes(`${stem}.glb`), 'need native cue for this key');
  }
  const { chromium } = createRequire(import.meta.url)(process.env.PW || 'playwright');
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH, args: GPU });
  host = { browser, origin: new URL(url).origin, close: () => browser.close() };
} else {
  // capture prepare creates empty media directories. Never pass a populated tree or links to page.mjs.
  const data = process.env.CUE_DATA;
  assert.ok(!input && data && lstatSync(data).isDirectory() && readdirSync(data, { withFileTypes: true }).every((entry) =>
    entry.isDirectory() && !readdirSync(`${data}/${entry.name}`).length), 'require an empty isolated CUE_DATA');
  const { open } = await import('./page.mjs');
  const { page, close } = await open({ w: 475, h: 751, dpr: 2, web: process.env.WEB, init, loud: false });
  host = { browser: page.context().browser(), origin: new URL(page.url()).origin, close };
  try {
    host.fixture = await box(page);
    rows = [host.fixture.example];
    await page.close();
  } catch (error) {
    await close();
    throw error;
  }
}
try {
  proof.chromium = host.browser.version();
  for (const row of rows) for (const viewport of sizes) proof.results.push(await pair(host, viewport, row));
  if (host.fixture) proof.controls = await controls(host, sizes[0], rows[0]);
  writeFileSync(`${out}/proof.json`, JSON.stringify(proof, null, 2));
} finally {
  await host.close();
}
console.log(`PASS S9 ${mode}`);
