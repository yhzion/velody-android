// Renders each scene in GPU Chromium at the Fold8 viewports and checks: no page errors,
// frame rate, and every readable text box fully inside the screen. Saves screenshots.
import { createRequire } from 'module';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');

const BASE = process.env.BASE || 'http://127.0.0.1:8790/';
const OUT = '/tmp/vproto/shots';
const VIEWPORTS = [
  { name: 'inner-landscape', width: 932, height: 704, dpr: 2.625 },
  { name: 'cover-portrait', width: 475, height: 751, dpr: 2.625 },
];
const RUNS = [
  { scene: 'music', t0: 12, secs: 14, shots: [3, 7, 11] },
  { scene: 'music', t0: 76, secs: 16, shots: [4, 9, 14] },
  { scene: 'weather', secs: 6, shots: [0.8, 4, 5.8] },
  { scene: 'agents', secs: 15, shots: [3, 6.5, 11, 14] },
];

const browser = await chromium.launch({
  executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome',
  headless: true,
  args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization', '--autoplay-policy=no-user-gesture-required'],
});
const report = [];
for (const vp of VIEWPORTS) {
  for (const run of RUNS) {
    const page = await browser.newPage({ viewport: { width: vp.width, height: vp.height }, deviceScaleFactor: vp.dpr });
    const errors = [];
    page.on('pageerror', (e) => errors.push(String(e).slice(0, 200)));
    page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text().slice(0, 200)); });
    const url = `${BASE}?scene=${run.scene}&sim=1${run.t0 ? `&t0=${run.t0}` : ''}`;
    await page.goto(url);
    const renderer = await page.evaluate(() => {
      const gl = document.createElement('canvas').getContext('webgl2');
      const info = gl?.getExtension('WEBGL_debug_renderer_info');
      return info ? gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : null;
    });
    const violations = [];
    const start = Date.now();
    let shotIdx = 0;
    const f0 = await page.evaluate(() => window.__frame?.frames ?? 0);
    while (Date.now() - start < run.secs * 1000) {
      await page.waitForTimeout(250);
      const el = (Date.now() - start) / 1000;
      const bad = await page.evaluate(() => {
        const out = [];
        const W = innerWidth;
        const H = innerHeight;
        const vis = (node) => {
          let o = 1;
          for (let n = node; n && n.nodeType === 1; n = n.parentElement) {
            const cs = getComputedStyle(n);
            if (cs.display === 'none' || cs.visibility === 'hidden') return 0;
            o *= parseFloat(cs.opacity);
          }
          return o;
        };
        const walker = document.createTreeWalker(document.querySelector('.overlay'), NodeFilter.SHOW_TEXT);
        for (let n = walker.nextNode(); n; n = walker.nextNode()) {
          if (!n.textContent.trim()) continue;
          const node = n.parentElement;
          if (vis(node) < 0.9) continue;
          const range = document.createRange();
          range.selectNodeContents(n);
          for (const r of range.getClientRects()) {
            if (r.width < 1) continue;
            if (r.left < -1 || r.top < -1 || r.right > W + 1 || r.bottom > H + 1) {
              out.push(`${node.className || node.tagName}:"${n.textContent.trim().slice(0, 18)}" ${Math.round(r.left)},${Math.round(r.top)},${Math.round(r.right)},${Math.round(r.bottom)}`);
            }
          }
        }
        return out;
      });
      for (const b of bad) violations.push(`${el.toFixed(1)}s ${b}`);
      if (shotIdx < run.shots.length && el >= run.shots[shotIdx]) {
        await page.screenshot({ path: `${OUT}/${vp.name}-${run.scene}${run.t0 ? `-${run.t0}` : ''}-${shotIdx}.png` });
        shotIdx += 1;
      }
    }
    const f1 = await page.evaluate(() => window.__frame?.frames ?? 0);
    const fps = (f1 - f0) / run.secs;
    report.push({ vp: vp.name, run: `${run.scene}${run.t0 ? `@${run.t0}` : ''}`, renderer: (renderer || '').slice(0, 60), fps: Math.round(fps), errors: [...new Set(errors)].slice(0, 5), violations: [...new Set(violations.map((v) => v.replace(/^[\d.]+s /, '')))].slice(0, 8), violationCount: violations.length });
    await page.close();
  }
}
await browser.close();
console.log(JSON.stringify(report, null, 1));
