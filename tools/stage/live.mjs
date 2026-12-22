// Drives the live stage in GPU Chromium: opens a situation, samples the screen while the stream
// builds up, and checks page errors, frame rate and text clipped by the screen edge.
import { createRequire } from 'module';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const [situation = 'weather', model = '', secs = '40', vpName = 'land', tag = ''] = process.argv.slice(2);
const VP = { land: { width: 932, height: 704 }, port: { width: 475, height: 751 } }[vpName];
const OUT = '/tmp/vproto/shots/live';
const browser = await chromium.launch({
  executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true,
  args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization', '--autoplay-policy=no-user-gesture-required', '--mute-audio'],
});
const page = await browser.newPage({ viewport: VP, deviceScaleFactor: 2 });
const errors = [];
page.on('pageerror', (e) => errors.push(String(e).slice(0, 160)));
page.on('console', (m) => { if (m.type() === 'error' || m.type() === 'warning') errors.push(m.text().slice(0, 160)); });
await page.goto(`http://127.0.0.1:8791/?${process.env.ASK ? `ask=${encodeURIComponent(process.env.ASK)}` : `open=${situation}`}${model ? `&model=${encodeURIComponent(model)}` : ''}`);
const t0 = Date.now();
const samples = [];
let shot = 0;
const shotEvery = Math.max(2, Math.round(Number(secs) / 8));
let f0 = await page.evaluate(() => window.__frames());
while (Date.now() - t0 < Number(secs) * 1000) {
  await page.waitForTimeout(1000);
  const el = Math.round((Date.now() - t0) / 1000);
  const s = await page.evaluate(() => {
    const st = window.__stage;
    const W = innerWidth, H = innerHeight;
    const clipped = [];
    const walker = document.createTreeWalker(document.getElementById('stage'), NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      if (!n.textContent.trim()) continue;
      let o = 1;
      for (let e = n.parentElement; e && e.nodeType === 1; e = e.parentElement) { const cs = getComputedStyle(e); if (cs.display === 'none' || cs.visibility === 'hidden') { o = 0; break; } o *= parseFloat(cs.opacity); }
      if (o < 0.5) continue;
      const r = document.createRange(); r.selectNodeContents(n);
      for (const b of r.getClientRects()) if (b.width > 1 && (b.left < -2 || b.top < -2 || b.right > W + 2 || b.bottom > H + 2)) clipped.push(n.textContent.trim().slice(0, 14));
    }
    const a = st.media.audio; const vd = st.video ? `V${st.video.id}:${st.video.state}` : ''; return { vd, cues: st.cues.size, queued: st.queue.length, velodies: st.velodies.size, clipped, audio: a ? `${a.currentTime.toFixed(1)}${a.paused ? 'P' : ''}/r${a.readyState}n${a.networkState}b${a.buffered.length ? a.buffered.end(a.buffered.length - 1).toFixed(0) : 0}${a.error ? ' ERR ' + a.error.message : ''}` : '' };
  });
  samples.push({ s: el, ...s });
  if (el % shotEvery === 0) await page.screenshot({ path: `${OUT}/${situation}${tag}-${vpName}-${String(shot++).padStart(2, '0')}.png` });
}
const fps = (await page.evaluate(() => window.__frames()) - f0) / Number(secs);
await browser.close();
const clipped = [...new Set(samples.flatMap((x) => x.clipped))];
console.log(JSON.stringify({ situation, model, vp: vpName, fps: Math.round(fps), errors: [...new Set(errors)].slice(0, 8), clipped, timeline: samples.filter((x, i) => i % 5 === 0).map((x) => `${x.s}s:${x.cues}c/${x.queued}q/${x.velodies}v ${x.audio}${x.vd}`) }, null, 0));
