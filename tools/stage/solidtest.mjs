// Things in three dimensions, seen as the boss sees them: each scenario drives the real page with real touches, takes
// pictures and measures. PW=<playwright> node tools/stage/solidtest.mjs <scenario> <out folder> [key ...]
// The server is the one on CUE_PORT (default 8203). `poster` makes a cut-out picture for a model that has none.
import { createRequire } from 'module';
import { mkdirSync } from 'fs';
const require = createRequire(import.meta.url);
const { chromium } = require(process.env.PW ?? '/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const [scenario = 'life', out = '/tmp/solidtest', ...keys] = process.argv.slice(2);
const inner = process.env.INNER === '1';
const key = keys[0] ?? '3d-test-helmet.glb';
const URL = `http://127.0.0.1:${process.env.CUE_PORT ?? 8203}/`;
mkdirSync(out, { recursive: true });

const b = await chromium.launch({ headless: true, executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization'] });
const ctx = await b.newContext({ viewport: inner ? { width: 932, height: 704 } : { width: 475, height: 751 }, deviceScaleFactor: 2, hasTouch: true });
const p = await ctx.newPage();
const errs = [];
p.on('console', (m) => ['error', 'warning'].includes(m.type()) && !/GPU stall|404/.test(m.text()) && errs.push(m.text().slice(0, 300)));
p.on('pageerror', (e) => errs.push(`PAGE ${e.stack.slice(0, 500)}`));
await p.goto(URL);
await p.waitForTimeout(900);
const cdp = await ctx.newCDPSession(p);

let n = 0;
const wait = (ms) => p.waitForTimeout(ms);
const shot = (name = '') => p.screenshot({ path: `${out}/${String(n++).padStart(2, '0')}${name && `-${name}`}.png` });
const cue = (xml, stream = 'q1') => p.evaluate(([xml, stream]) => window.__stage.handle({ type: 'cue', stream, xml }), [xml, stream]);
const st = () => p.evaluate(() => window.__stage.solids ?? []);
const start = () => p.evaluate(() => window.__stage.handle({ type: 'stream', id: 'q1', state: 'start' }));
const NIGHT = '<cue id="scene" op="scene" palette="#ffd27a #ff8fb8 #9fe8ff #b8a6ff #ffffff" ink="#fff7ea" bg="radial-gradient(90% 60% at 50% 45%, #3a2a5a, #0a0814 80%)" camera="0"></cue>';
const DAY = '<cue id="scene" op="scene" palette="#2f7de1 #ff7a59 #ffc83d #57b894 #20304a" ink="#1d2a3f" bg="linear-gradient(#f7f3ea, #dfe9ee)" camera="0"></cue>';
const thing = (k = key, place = '0.08 0.2 0.84 0.5', inside = '', id = 'thing') => cue(`<cue id="${id}" layer="art" place="${place}"><figure data-material="${k}">${inside}</figure></cue>`);
const until = async (test, ms = 15000) => {
  for (const t = Date.now(); Date.now() - t < ms; ) {
    if (test(await st())) return true;
    await wait(30);
  }
  console.log('waited in vain', JSON.stringify(await st()));
  return false;
};
const touch = (type, pts) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: pts });
const drag = async (from, to, steps = 12) => {
  await touch('touchStart', [{ x: from[0], y: from[1] }]);
  for (let i = 1; i <= steps; i++) {
    await touch('touchMove', [{ x: from[0] + ((to[0] - from[0]) * i) / steps, y: from[1] + ((to[1] - from[1]) * i) / steps }]);
    await wait(12);
  }
};
const pinch = async (c, a, z, steps = 14) => {
  const at = (d) => [{ x: c[0] - d, y: c[1], id: 1 }, { x: c[0] + d, y: c[1], id: 2 }];
  await touch('touchStart', at(a));
  for (let i = 1; i <= steps; i++) {
    await touch('touchMove', at(a + ((z - a) * i) / steps));
    await wait(14);
  }
};
const line = async (name) => console.log(name.padEnd(9), JSON.stringify((await st()).map(({ tags, ...s }) => s)));
/** Frames per second, the longest gap, and how long the page's own frame work takes, over ms. */
const pace = (ms = 2000) => p.evaluate((ms) => new Promise((r) => {
  const gaps = [];
  let last = performance.now();
  const t0 = last;
  const d0 = window.__stage.solids?.[0]?.draws ?? 0;
  const f = (t) => {
    gaps.push(t - last);
    last = t;
    if (t - t0 < ms) return requestAnimationFrame(f);
    gaps.sort((a, b) => a - b);
    r({ fps: Math.round((gaps.length * 1000) / (t - t0)), p99: +gaps[Math.floor(gaps.length * 0.99)].toFixed(1), draws: (window.__stage.solids?.[0]?.draws ?? 0) - d0 });
  };
  requestAnimationFrame(f);
}), ms);

const scenarios = {
  /** A cut-out picture of a model from a chosen pose, taken with another lens than the stage's, as a photograph is. */
  async poster() {
    const [, yaw = '0.6', pitch = '0.15'] = keys;
    await p.setViewportSize({ width: 700, height: 700 });
    await p.evaluate(async ([k, yaw, pitch]) => {
      const T = await import('three');
      const { GLTFLoader } = await import('three/addons/loaders/GLTFLoader.js');
      const { MeshoptDecoder } = await import('three/addons/libs/meshopt_decoder.module.js');
      const { RoomEnvironment } = await import('three/addons/environments/RoomEnvironment.js');
      const g = await new GLTFLoader().setMeshoptDecoder(MeshoptDecoder).loadAsync(`media/materials/${k}`);
      if (g.animations.length) {
        const m = new T.AnimationMixer(g.scene);
        m.clipAction(g.animations[0]).play();
        m.setTime(0);
      }
      const r = new T.WebGLRenderer({ alpha: true, antialias: true });
      r.setSize(700, 700);
      r.toneMapping = T.NeutralToneMapping;
      const s = new T.Scene();
      s.environment = new T.PMREMGenerator(r).fromScene(new RoomEnvironment(), 0.04).texture;
      g.scene.traverse((o) => (o.frustumCulled = false));
      const box = new T.Box3().setFromObject(g.scene, true);
      const size = box.getSize(new T.Vector3()).length();
      g.scene.position.sub(box.getCenter(new T.Vector3()));
      const turn = new T.Group();
      turn.rotation.set(+pitch, +yaw, 0);
      turn.add(g.scene);
      s.add(turn);
      const c = new T.PerspectiveCamera(38, 1, size / 100, size * 10);
      c.position.z = size * 1.55;
      await r.compileAsync(s, c);
      r.render(s, c);
      document.body.replaceChildren(r.domElement);
      document.body.style.background = document.documentElement.style.background = 'transparent';
    }, [key, yaw, pitch]);
    await wait(2500); // large pictures inside a model take a while to reach the GPU
    await p.screenshot({ path: `${out}/${key.replace(/glb$/, 'png')}`, omitBackground: true });
  },

  /** The picture becomes the thing: is there any jump between the last flat frame and the first solid one? */
  async form() {
    await start();
    await cue(process.env.DAY ? DAY : NIGHT);
    await thing();
    let flat = null;
    for (let i = 0; i < 400; i++) { // screenshots are slow, so the page is stopped at the moment itself
      const s = (await st())[0];
      if (s?.ready) break;
      flat = await p.screenshot();
      await wait(20);
    }
    const { writeFileSync } = await import('fs');
    writeFileSync(`${out}/00-flat.png`, flat);
    n = 1;
    await line('first');
    for (const f of [0, 0.15, 0.3, 0.45, 0.6, 0.75, 0.9, 1]) {
      await until((s) => s[0].form >= f);
      await shot(`form${f}`);
    }
    await wait(3500);
    await shot('later');
    await line('later');
  },

  /** Arrives, is turned, thrown, pulled large, let go, travels, is sent back to its front, leaves. */
  async life() {
    await start();
    await cue(NIGHT);
    await thing();
    await until((s) => s[0]?.form === 1);
    await shot('formed');
    const at = (await st())[0].at;
    const mid = [at[0], at[1]];
    await drag([mid[0] - 80, mid[1]], [mid[0] + 90, mid[1] + 50]);
    await touch('touchEnd', []); // at once: a finger that waits before it lets go does not throw
    await line('let go');
    await wait(600);
    await line('thrown');
    await pinch(mid, 40, 190);
    await line('pulled');
    await shot('pulled');
    await touch('touchEnd', []);
    await wait(1300);
    await line('whole');
    await shot('whole');
    await thing(key, '0.52 0.02 0.46 0.3');
    await wait(1800);
    await line('moved');
    await shot('moved');
    const b2 = (await st())[0].at;
    for (let i = 0; i < 2; i++) {
      await touch('touchStart', [{ x: b2[0], y: b2[1] }]);
      await wait(40);
      await touch('touchEnd', []);
      await wait(90);
    }
    await wait(3000);
    await line('front');
    await shot('front');
    console.log('at rest', await pace());
    await cue('<cue id="thing" op="remove"></cue>');
    await wait(260);
    await shot('leaving');
    await wait(900);
    await line('gone');
  },

  /** Words on its parts while it sways and while a finger turns it. LABELS="x y z word|..." */
  async words() {
    await start();
    await cue(process.env.DAY ? DAY : NIGHT);
    const words = (process.env.LABELS ?? '0 .75 .4 헬멧 윗면|0 .1 .9 바이저|-.8 0 .2 귀 덮개|.8 -.1 .2 산소관|0 -.7 .5 턱|0 .2 -.9 뒤통수').split('|')
      .map((w) => { const [x, y, z, ...t] = w.trim().split(' '); return `<span data-at="${x} ${y} ${z}">${t.join(' ')}</span>`; }).join('');
    const xml = `<cue id="thing" layer="art" place="${process.env.PLACE ?? '0.08 0.16 0.84 0.6'}"><style>span { font: 600 15px Pretendard; color: var(--ink); animation: rise .6s cubic-bezier(.2,.9,.2,1) both; } @keyframes rise { from { opacity: 0; transform: translateY(8px); } }</style><figure data-material="${key}">${words}</figure></cue>`;
    await cue(xml);
    await wait(700);
    await shot('flat');
    await until((s) => s[0]?.form === 1);
    let clash = 0;
    let off = 0;
    const check = async () => {
      const boxes = await p.evaluate(() => [...document.querySelectorAll('.solid-tag')].filter((e) => +e.style.opacity > 0.05 && e.style.visibility !== 'hidden').map((e) => { const r = e.getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; }));
      boxes.forEach((a, i) => {
        if (a[0] < 0 || a[1] < 0 || a[2] > p.viewportSize().width || a[3] > p.viewportSize().height) off++;
        for (const q of boxes.slice(i + 1)) if (a[0] < q[2] && q[0] < a[2] && a[1] < q[3] && q[1] < a[3]) clash++;
      });
    };
    for (let i = 0; i < 6; i++) {
      await wait(700);
      await check();
      if (i % 2 === 0) await shot('sway');
    }
    const at = (await st())[0].at;
    await touch('touchStart', [{ x: at[0] - 100, y: at[1] }]);
    for (let i = 1; i <= 60; i++) {
      await touch('touchMove', [{ x: at[0] - 100 + i * 4, y: at[1] + Math.sin(i / 8) * 60 }]);
      await wait(14);
      await check();
      if (i % 20 === 0) await shot('turned');
    }
    await touch('touchEnd', []);
    console.log('overlaps', clash, 'outside', off, JSON.stringify((await st())[0].tags));
  },

  /** Several at once, each in its place, then a song's beat. */
  async many() {
    const set = keys.length ? keys : ['3d-test-helmet.glb', '3d-test-fox.glb', '3d-test-lantern.glb'];
    await start();
    await cue(NIGHT);
    const places = inner ? ['0.02 0.2 0.32 0.6', '0.34 0.2 0.32 0.6', '0.67 0.2 0.32 0.6'] : ['0.05 0.02 0.9 0.34', '0.02 0.4 0.46 0.4', '0.52 0.4 0.46 0.4'];
    for (const [i, k] of set.entries()) await thing(k, places[i], '', `t${i}`);
    const loading = await pace(3500);
    await until((s) => s.length === set.length && s.every((o) => o.form === 1 || o.failed));
    await shot('three');
    console.log('while loading', loading, 'moving', await pace(3000));
    await p.evaluate(() => setInterval(() => { window.__stage.sig.pulse = 1; window.__stage.sig.bass = 0.9; }, 500));
    await wait(400);
    for (let i = 0; i < 3; i++) { await shot('beat'); await wait(170); }
    console.log('dancing', await pace(2000));
    await line('all');
  },

  /** Every model on its own, by night and by day. */
  async gallery() {
    for (const k of keys) {
      await start();
      await cue(process.env.DAY ? DAY : NIGHT);
      await thing(k, '0.06 0.1 0.88 0.7', '', 'g');
      await until((s) => s.some((o) => o.id === k && (o.form === 1 || o.failed)));
      await shot(k.replace('.glb', ''));
      await wait(4200);
      await shot(`${k.replace('.glb', '')}-side`);
      await line('');
    }
  },

  /** Its picture never comes: the thing still forms, and the page goes on to the next cue. */
  async bare() {
    await p.route('**/media/materials/*.png', (r) => r.fulfill({ status: 404, body: '' }));
    await start();
    await cue(NIGHT);
    await thing();
    await until((s) => s[0]?.form === 1);
    await wait(500);
    await shot('formed');
    await cue('<cue id="next" layer="text" place="0.1 0.75 0.8 0.15"><p>next</p></cue>');
    await wait(600);
    console.log('next cue on screen', await p.evaluate(() => [...document.querySelectorAll('.cue')].some((c) => c.textContent.trim() === 'next')));
    await line('bare');
    await cue('<cue id="thing" op="remove"></cue>');
    await wait(1500);
    await line('gone');
  },

  /** The GPU is taken away and given back. */
  async loss() {
    await start();
    await cue(NIGHT);
    await thing();
    await until((s) => s[0]?.form === 1);
    await p.evaluate(() => { window.__gl = document.getElementById('solids').getContext('webgl2').getExtension('WEBGL_lose_context'); window.__gl.loseContext(); });
    await wait(400);
    await shot('lost');
    await p.evaluate(() => window.__gl.restoreContext());
    await wait(800);
    await shot('back');
    await line('back');
  },
};

await scenarios[scenario]();
console.log('errors', errs);
await b.close();
