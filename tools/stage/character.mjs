// Velody the actress, laid out as sheets to look at: her emotions, their mixtures, poses and wardrobe, painted by her own shaders.
//   node tools/stage/character.mjs faces|blends|grid|blind|all [out dir]
import { createRequire } from 'module';
import { createServer } from 'http';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const [what = 'all', OUT = '/tmp/velody-character'] = process.argv.slice(2);
const WEB = process.env.WEB || path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web');
fs.mkdirSync(OUT, { recursive: true });

/** For the boss; everything else is English. */
const KO = { joy: '기쁨', mirth: '폭소', tender: '다정', love: '사랑', shy: '수줍음', longing: '그리움', sad: '슬픔', grief: '오열', pain: '아픔', anger: '분노', defiance: '당당한 반항', mischief: '장난', pride: '뿌듯함', cool: '시크', awe: '감탄',
  surprise: '깜짝', fear: '겁', disgust: '질색', resolve: '결심', dream: '몽상', bliss: '흐뭇', weary: '지침', confusion: '갸우뚱', passion: '열창' };
const BLENDS = [
  ['smiling through tears', { joy: 0.85, grief: 0.7 }, '울면서 웃음'], ['angry but in love', { anger: 0.9, love: 0.9 }, '화났지만 사랑함'], ['proud and shy', { pride: 0.8, shy: 0.75 }, '뿌듯한데 수줍음'],
  ['scared but determined', { fear: 0.75, resolve: 0.85 }, '무섭지만 결심'], ['laughing until crying', { mirth: 1, grief: 0.55 }, '웃다가 눈물'], ['flirting with a wink', { mischief: 0.6, love: 0.35 }, '윙크하며 꼬시기', { lidDR: 1, lidUR: 0, squeezeR: 0, heart: 0, tongue: 0, corner: 1, jaw: 0.35, teeth: 1 }],
  ['sad and angry, betrayed', { anger: 0.8, sad: 0.85 }, '배신감'], ['dreamily in love', { dream: 0.8, tender: 0.6 }, '사랑에 취함'], ['disgusted surprise', { disgust: 0.9, surprise: 0.7 }, '경악'], ['exhausted but happy', { weary: 0.8, bliss: 0.55 }, '지쳤지만 행복'],
];

const PAGE = `<!doctype html><link rel=icon href=data:,><style>body{margin:0;overflow:hidden}#stage{position:fixed;inset:0;background:#0a0c16}.layer{position:absolute;inset:0}#velody{position:absolute;inset:0;width:100%;height:100%}</style>
<div id=stage><div class=layer></div><svg id=velody xmlns="http://www.w3.org/2000/svg"><defs></defs></svg><div class=layer></div></div>
<script type=module>
import { Velody } from './velody.js';
import * as face from './face.js';
import * as wardrobe from './wardrobe.js';
const root = document.getElementById('velody');
const sig = { t: 0, beat: -1, phase: 0, pulse: 0, down: 0, bar: 0, energy: 0, bass: 0, mid: 0, high: 0, onset: 0, section: 0, hit: 0, line: -1, lineP: 0, voice: 0, mic: 0 };
let t = 10;
window.T = { Velody, face, wardrobe, sig, get t() { return t; }, v: new Velody(root, 'velody', {}),
  step(n = 1, dt = 1 / 60) { for (let i = 0; i < n; i++) { t += dt; T.v.frame(t, dt, sig); } },
  /** A new creature for every picture, so that none carries anything over from the last. */
  async fresh(r, palette) {
    T.v.dispose();
    T.v = new Velody(root, 'velody', {});
    T.v.setPalette(palette, true);
    T.v.place(innerWidth / 2, innerHeight / 2, r, true);
    T.v.blinkAt = 1e9;
    T.v.gaze = { yaw: 0, pitch: 0, until: 1e9 };
    T.step(10);
  },
  /** Her canvas onto a sheet, in the task in which it was painted. */
  async shoot(ctx, x, y, w, h) {
    await null; await null;
    const p = T.v.painter;
    const d = p.dpr;
    ctx.save();
    ctx.beginPath(); ctx.rect(x, y, w, h); ctx.clip();
    ctx.drawImage(p.canvas, x + w / 2 - (innerWidth / 2 - p.box.x) * d, y + h / 2 - (innerHeight / 2 - p.box.y) * d);
    ctx.restore();
  },
};
</script>`;
const server = createServer((q, r) => {
  const name = q.url.split('?')[0];
  if (name === '/') return r.setHeader('content-type', 'text/html').end(PAGE);
  const f = path.join(WEB, path.normalize(name));
  if (!fs.existsSync(f)) return r.writeHead(404).end();
  r.setHeader('content-type', f.endsWith('.js') ? 'text/javascript' : 'application/octet-stream').end(fs.readFileSync(f));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true, args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization'] });
const errors = [];
const page = await browser.newPage({ viewport: { width: 500, height: 500 }, deviceScaleFactor: 2 });
page.on('pageerror', (e) => errors.push(String(e.stack || e).slice(0, 1500)));
page.on('console', (m) => ['error', 'warning'].includes(m.type()) && errors.push(m.text().slice(0, 1500)));
await page.goto(`http://127.0.0.1:${server.address().port}/`);
await page.waitForFunction(() => window.T, null, { timeout: 8000 }).catch(() => { console.log(errors.join('\n')); process.exit(1); });
await page.evaluate(() => T.v.place(250, 250, 100, true));
await page.waitForTimeout(1500);

const PALETTES = [['#9fe8ff', '#b8a6ff', '#ff9ec7'], ['#FFE3A8', '#FF9A6B', '#D94F8C'], ['#D5FFE0', '#5FE0A0', '#1F7F9A'], ['#FFD6F2', '#FF7AC0', '#7A4BFF']];

/** cells: [{ mix, pull, label, note, r }]; all of one size in rows of `cols`. */
async function sheet(name, cells, { cols, w, h, title = '', settle = 0.45, colour = true, text = true }) {
  const url = await page.evaluate(async ({ cells, cols, w, h, title, settle, PALETTES, colour, text }) => {
    const top = title ? 90 : 0;
    const line = text ? 54 : 0;
    const c = Object.assign(document.createElement('canvas'), { width: cols * w, height: top + Math.ceil(cells.length / cols) * (h + line) });
    const ctx = c.getContext('2d');
    ctx.fillStyle = '#0d1020';
    ctx.fillRect(0, 0, c.width, c.height);
    ctx.textAlign = 'center';
    ctx.fillStyle = '#fff';
    ctx.font = '600 44px "Noto Sans CJK KR", "Noto Sans KR", sans-serif';
    if (title) ctx.fillText(title, c.width / 2, 60);
    for (const [i, cell] of cells.entries()) {
      const x = (i % cols) * w;
      const y = top + Math.floor(i / cols) * (h + line);
      await T.fresh(cell.r, cell.tint ?? PALETTES[colour ? (cell.colour ?? i) % PALETTES.length : 0]);
      if (cell.y) T.v.place(innerWidth / 2, innerHeight / 2 + cell.y, cell.r, true);
      T.v.painter.tailor.clear();
      for (const l of cell.look ?? []) if (!T.v.wear(l, 99)) throw new Error(`no such look: ${l}`);
      for (let n = 0; cell.look && n < 200 && (n < 4 || T.v.painter.tailor.waiting.length || [...T.v.painter.tailor.drawings.values()].some((d) => !d.ready)); n++) {
        T.step(1);
        await new Promise((ok) => setTimeout(ok, 5));
      }
      if (cell.mix) T.v.feel(cell.mix, { at: T.t + 0.75, hold: 9, pull: cell.pull });
      if (cell.look) T.step(40);
      T.step(Math.round((0.75 + (cell.settle ?? settle)) * 60));
      await T.shoot(ctx, x, y, w, h);
      if (text) {
        ctx.fillStyle = '#fff';
        ctx.font = '600 28px "Noto Sans CJK KR", "Noto Sans KR", sans-serif';
        ctx.fillText(cell.label, x + w / 2, y + h + 22);
        ctx.fillStyle = '#9aa3c7';
        ctx.font = '400 20px "Noto Sans CJK KR", "Noto Sans KR", sans-serif';
        ctx.fillText(cell.note ?? '', x + w / 2, y + h + 46);
      }
    }
    return c.toDataURL('image/png');
  }, { cells, cols, w, h, title, settle, PALETTES, colour, text });
  fs.writeFileSync(`${OUT}/${name}.png`, Buffer.from(url.split(',')[1], 'base64'));
  console.log(`${OUT}/${name}.png`);
}

const FEEL = [{ joy: 0.9 }, { cool: 1 }, { bliss: 0.9 }, { mischief: 0.8 }, { tender: 0.8 }, { pride: 0.9 }, { awe: 0.5, joy: 0.6 }, null];
const scenes = {
  async hair() {
    const list = await page.evaluate(() => Object.entries(T.wardrobe.HAIR).flatMap(([n, h]) => Object.keys(h.ways).map((w) => [n, w])));
    const C = ['#4a2c23', '#1d1a26', '#d9a05b', '#ff8fb8', '#7a4bd6', '#c2452f'];
    await sheet('hair', list.map(([n, w], i) => ({ look: [`+${n}:${w} ${C[i % C.length]}`], mix: FEEL[i % FEEL.length], label: `${n} ${w}`, r: 44, y: -8 })), { cols: 6, w: 330, h: 370, title: '머리 모양' });
  },
  async wardrobe() {
    const list = await page.evaluate(() => Object.entries(T.wardrobe.PIECES).filter(([n]) => !['fringe', 'bun', 'bob', 'scrunchie', 'hood'].includes(n)).flatMap(([n, p]) => (typeof p.art === 'string' ? [[n, '']] : Object.keys(p.art).map((w) => [n, w]))));
    for (let k = 0; k * 40 < list.length; k++) await sheet(`wardrobe-${k + 1}`, list.slice(k * 40, k * 40 + 40).map(([n, w], i) => ({ look: [`+${n}${w && `:${w}`}${/cap|sash|sign|varsity|plain/.test(n + w) ? ' "404"' : ''}`], mix: FEEL[i % FEEL.length], label: `${n} ${w}`, r: 36, y: /umbrella|bunnyears|tophat|party/.test(n) ? 18 : 4 })), { cols: 8, w: 250, h: 270 });
  },
  async faces() {
    const names = await page.evaluate(() => T.face.FEELINGS);
    const cells = [{ mix: null, label: '평소', note: 'rest' }, ...names.map((n) => ({ mix: { [n]: 1 }, label: KO[n], note: n }))];
    await sheet('faces-large', cells.map((c) => ({ ...c, r: 82 })), { cols: 5, w: 400, h: 400, title: '표정 바탕 24가지' });
    await sheet('faces-phone', cells.map((c) => ({ ...c, r: 34 })), { cols: 9, w: 170, h: 170, title: '폰에서 보이는 크기' });
  },
  async blends() {
    await sheet('blends', BLENDS.map(([note, mix, label, pull]) => ({ mix, pull, label, note, r: 82 })), { cols: 5, w: 400, h: 400, title: '섞은 표정' });
  },
};
for (const name of what === 'all' ? Object.keys(scenes) : what.split(',')) await scenes[name]();
await browser.close();
server.close();
if (errors.length) {
  console.log('PAGE ERRORS\n' + [...new Set(errors)].join('\n'));
  process.exit(1);
}
