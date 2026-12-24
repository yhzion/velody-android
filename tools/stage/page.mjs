// The real page in a browser of its own, served from this checkout, with a player that can be wound: for the tools that look at songs.
import { createRequire } from 'module';
import { createServer } from 'http';
import fs from 'fs';
import os from 'os';
import path from 'path';
import { fileURLToPath } from 'url';
import { CPU, GPU, room } from './room.mjs';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const DATA = process.env.CUE_DATA || `${os.homedir()}/.local/share/velody/stage`;
const WEB = path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web');
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.webp': 'image/webp', '.png': 'image/png', '.jpg': 'image/jpeg', '.svg': 'image/svg+xml', '.woff2': 'font/woff2', '.wasm': 'application/wasm', '.json': 'application/json' };

/** {page, feed(rows, song), close()}. `init` runs in the page before it is loaded; `args` are more switches for the browser. */
export async function open({ w, h, dpr = 1, args = [], init = null, web = WEB, loud = true }) {
  const server = createServer((q, r) => {
    const name = path.normalize(decodeURIComponent(q.url.split('?')[0]));
    const at = name === '/' ? `${web}/index.html` : name.startsWith('/fonts/') ? DATA + name : name.startsWith('/media/') ? DATA + name.slice(6) : web + name;
    if (!fs.existsSync(at)) return r.writeHead(404).end();
    r.setHeader('content-type', TYPES[path.extname(at)] ?? 'application/octet-stream');
    r.end(fs.readFileSync(at));
  });
  await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
  const browser = await chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true, args: [...(room() ? GPU : CPU), ...args] });
  const page = await browser.newPage({ viewport: { width: w, height: h }, deviceScaleFactor: dpr });
  // Over Vulkan a new browser loses the first surface it is asked for: that is this one, and not hers.
  await page.evaluate(async () => {
    const canvas = document.createElement('canvas');
    if (canvas.getContext('webgl2')) await Promise.race([new Promise((ok) => canvas.addEventListener('webglcontextlost', ok)), new Promise((ok) => setTimeout(ok, 500))]);
  });
  const said = [];
  const note = (text) => {
    if (loud && !said.includes(text)) console.log(text);
    said.push(text);
  };
  page.on('pageerror', (e) => note(`PAGE ERROR ${String(e.stack || e).slice(0, 700)}`));
  page.on('console', (m) => /warning|error/.test(m.type()) && !/GPU stall|Driver Message|404/.test(m.text()) && note(m.text().slice(0, 900)));
  if (init) await page.addInitScript(init);
  await page.goto(`http://127.0.0.1:${server.address().port}/?app=1`);
  await page.waitForFunction(() => window.__stage?.letters);
  /** Everything of a recording at once; the player stands still at 0 until it is wound. */
  const feed = (rows, song) => page.evaluate(([rows, id]) => {
    const player = (window.player = {
      at: 0, zero: performance.now(), playing: false,
      now: () => player.at + (player.playing ? (performance.now() - player.zero) / 1000 : 0),
      tell: () => velody.receive({ type: 'music', id, position: player.now() * 1000, playing: player.playing }),
      to(t, playing = true) {
        Object.assign(player, { at: t, zero: performance.now(), playing });
        player.tell();
      },
    });
    for (const m of rows) {
      if (m.type === 'play') continue;
      if (m.type === 'data' && /^(music|space)$/.test(m.key)) m.value.id = id;
      __stage.handle(m);
    }
    player.to(0, false);
    setInterval(player.tell, 250);
  }, [rows, song.id ?? 'song']);
  return { page, feed, said, close: async () => (await browser.close(), server.close()) };
}
