// Velody the actress, laid out as sheets to look at: her emotions, their mixtures, poses and wardrobe, painted by her own shaders.
//   node tools/stage/character.mjs faces|blends|hair|wardrobe|all [out dir]
//   node tools/stage/character.mjs film <out dir> <plan.json:from:seconds:audio file> ...
//   node tools/stage/character.mjs strip <out dir> <plan.json of acting_try.py> ...
import { createRequire } from 'module';
import { spawn, spawnSync } from 'child_process';
import { once } from 'events';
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

const COMBINATIONS = [
  ['404 스트리트', ['+twintails:low #4a2c23', '+hoodie:zip #5b5bd6', '+cap:front #1c1d26 #e8323c "404"', '+headphones #e8323c'], { mischief: 0.7, cool: 0.6 }],
  ['체리 슬러시', ['+ponytail:high #1d1a26 #ff5f8f', '+dress:flared #ff5f8f @dots', '+necklace:pearls', '!slush'], { bliss: 0.9 }],
  ['밤의 발라드', ['+bob #2b2740', '+coat #39406b', '+scarf #c9b6ff', '!umbrella #7a8bd6'], { longing: 0.8, sad: 0.4 }],
  ['록 스타', ['+bob #c2452f', '+jacket:leather', '+choker:spikes', '!guitar:electric #e8323c'], { passion: 0.9 }],
  ['여왕', ['+bun #d9a05b', '+dress:flared #6a2fb0 @stars', '+crown', '+necklace:pearls'], { pride: 0.9 }],
  ['첫사랑', ['+twintails:high #7a4bd6 #ffd23f', '+overalls', '+glasses', '!heart:full'], { love: 0.8, shy: 0.6 }],
  ['겨울 산책', ['+braids #d9a05b', '+coat #b5563f', '+beanie:pompom', '+scarf #ffffff'], { tender: 0.8 }],
  ['훈련', ['+ponytail:high #1d1a26 #1fd18a', '+tracksuit #1f9d6b', '+gloves #ffffff #1fd18a', '!whistle'], { resolve: 0.9 }],
  ['파티', ['+bob #ff8fb8', '+dress:flared #1a1a2e @stars', '+party', '+sunglasses:heart'], { joy: 1 }],
  ['마이크 앞', ['+ponytail:low #4a2c23', '+jacket:denim', '+earrings', '!mic:hand'], { passion: 0.7, tender: 0.4 }],
  ['천사', ['+bob #f2d9a0', '+dress:flared #ffffff', '+wings:angel', '+halo'], { awe: 0.6, bliss: 0.5 }],
  ['느긋한 오후', ['+bun #7b4a2f', '+hoodie:plain #f2a65a', '+earphones #ffffff', '!phone:smart'], { cool: 0.4, bliss: 0.5 }],
];
const PAGE = `<!doctype html><link rel=icon href=data:,><style>body{margin:0;overflow:hidden}#stage{position:fixed;inset:0;background:#0a0c16}.layer{position:absolute;inset:0}#velody{position:absolute;inset:0;width:100%;height:100%}</style>
<div id=stage><div class=layer></div><svg id=velody xmlns="http://www.w3.org/2000/svg"><defs></defs></svg><div class=layer></div></div>
<script type=module>
import { Velody } from './velody.js';
import * as face from './face.js';
import * as wardrobe from './wardrobe.js';
import { readFeel, readRows, Score, wordsOf } from './score.js';
const root = document.getElementById('velody');
const sig = { t: 0, beat: -1, phase: 0, pulse: 0, down: 0, bar: 0, energy: 0, bass: 0, mid: 0, high: 0, onset: 0, section: 0, hit: 0, line: -1, lineP: 0, voice: 0, mic: 0 };
let t = 10;
window.T = { Velody, face, wardrobe, readFeel, readRows, Score, wordsOf, sig, get t() { return t; }, v: new Velody(root, 'velody', {}),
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
page.on('response', (r) => r.status() >= 400 && errors.push(r.url()));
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
  async combinations() {
    await sheet('combinations', COMBINATIONS.map(([label, look, mix, tint]) => ({ look, mix, tint, label, note: '', r: 58, y: 6 })), { cols: 4, w: 440, h: 440, title: '열두 가지 차림' });
  },
  async blends() {
    await sheet('blends', BLENDS.map(([note, mix, label, pull]) => ({ mix, pull, label, note, r: 82 })), { cols: 5, w: 400, h: 400, title: '섞은 표정' });
  },
};
/** A song played through on a clock of its own: her pictures at the moments her looks change, with the line that is sung under each.
 *  `plan` is what acting_try.py wrote; without rows in it the page's own rule plays. */
async function strip(file, name, { cols = 6, most = 24, w = 330, h = 330, r = 40 } = {}) {
  const plan = JSON.parse(fs.readFileSync(file, 'utf8'));
  const { url, told } = await page.evaluate(async ({ plan, cols, most, w, h, r }) => {
    const { music } = plan;
    const own = {};
    for (const p of plan.pieces ?? []) {
      const piece = T.wardrobe.tailored({ name: (p.id ?? '').toLowerCase().replace(/[^a-z0-9]/g, ''), at: p.at, c: p.colors.match(/#[0-9a-f]{6}/gi) ?? [], art: p.art });
      if (piece) own[p.id.toLowerCase().replace(/[^a-z0-9]/g, '')] = piece;
    }
    const rows = T.readRows(plan.raw ?? '').map((a) => ({ ...a, mix: T.readFeel(a.feel), look: a.look.map((l) => T.wardrobe.readLook(l, own)).filter(Boolean), tint: a.tint.length ? a.tint : null }));
    const score = new T.Score();
    score.set(music, rows, (at) => +at.slice(2));
    await T.fresh(r, ['#9fe8ff', '#b8a6ff', '#ff9ec7']);
    const v = T.v;
    v.mood = 'dance';
    v.blinkAt = 0;
    v.gaze.until = 0;
    v.place(innerWidth / 2, innerHeight / 2 + 8, r, true);
    v.wardrobe.begin(own);
    const changes = score.acts.filter((a) => a.look?.some((l) => (typeof l === 'string' ? l[0] : l.op) !== '-'));
    const step = Math.max(1, changes.length / most);
    const shots = Array.from({ length: Math.min(most, changes.length) }, (_, i) => changes[Math.floor(i * step)]);
    const line = 74, top = 120;
    const c = Object.assign(document.createElement('canvas'), { width: cols * w, height: top + Math.ceil(shots.length / cols) * (h + line) });
    const ctx = c.getContext('2d');
    ctx.fillStyle = '#0d1020';
    ctx.fillRect(0, 0, c.width, c.height);
    const font = (s, k = 600) => (ctx.font = `${k} ${s}px "Noto Sans CJK KR", "Noto Sans KR", sans-serif`);
    ctx.textAlign = 'center';
    ctx.fillStyle = '#fff';
    font(40);
    ctx.fillText(`${music.title} · ${music.artist ?? ''}`, c.width / 2, 52);
    font(22, 400);
    ctx.fillStyle = '#9aa3c7';
    ctx.fillText(plan.idea ?? '', c.width / 2, 92, c.width - 40);
    const sig = T.sig;
    const B = music.beats;
    const told = [];
    let t = 0, b = -1;
    for (const [i, a] of shots.entries()) {
      const until = a.t + 0.5;
      for (; t < until; t += 1 / 60) {
        while (B.beats[b + 1] <= t) {
          b++;
          v.beat(0.8, b % 4 === 0);
        }
        const f = Math.floor(t * B.fps);
        Object.assign(sig, { t, beat: b, phase: b < 0 ? 0 : Math.min(1, (t - B.beats[b]) / ((B.beats[b + 1] ?? t + 1) - B.beats[b])), energy: B.energy[f] ?? 0.5, bass: B.bass[f] ?? 0.5, mid: B.mid[f] ?? 0.5 });
        const l = music.lyrics.findLast((q) => q.t <= t);
        sig.lips ??= { k: 0, jaw: 0, width: 0, round: 0, teeth: 0, open: 0 };
        if (l) T.face.lipsAt(l, t, sig.lips);
        score.step(t, (act, wait, hold) => {
          const at = T.t + wait;
          if (act.mix) v.feel(act.mix, { at, hold });
          if (act.whole) v.wardrobe.become(act.look);
          else for (const [k, q] of (act.look ?? []).entries()) v.wardrobe.due.push({ at: at - 0.12 + k * 0.05, what: [q, hold] });
          if (act.tint) v.setPalette(act.tint);
        });
        score.early(t, (look, soon) => v.wardrobe.prepare(look, soon));
        T.step(1);
        await null; await null; // she is painted
        for (let n = 0; n < 200 && !v.painter.tailor.waiting.length && [...v.painter.tailor.drawings.values()].some((d) => d.placed && !d.ready); n++) await new Promise((ok) => setTimeout(ok, 1)); // the clock here runs faster than pictures come
      }
      const x = (i % cols) * w, y = top + Math.floor(i / cols) * (h + line);
      T.step(1);
      t += 1 / 60;
      await T.shoot(ctx, x, y, w, h);
      const l = music.lyrics.findLast((q) => q.t <= a.t + 0.05);
      const words = l ? T.wordsOf(l) : [];
      const on = words.findLastIndex((q) => q.t <= a.t + 0.05);
      font(20);
      let from = Math.max(0, on - 2);
      const part = words.slice(from, from + 6).map((q) => q.text);
      const wide = ctx.measureText(part.join(' ')).width, k = Math.min(1, (w - 16) / wide);
      font(20 * k);
      let px = x + w / 2 - ctx.measureText(part.join(' ')).width / 2;
      ctx.textAlign = 'left';
      for (const [j, q] of part.entries()) {
        ctx.fillStyle = from + j === on ? '#ffd75e' : '#e8ecff';
        ctx.fillText(q, px, y + h + 22);
        px += ctx.measureText(`${q} `).width;
      }
      ctx.textAlign = 'center';
      ctx.fillStyle = '#7f88b0';
      font(15, 400);
      const say = (q) => (typeof q === 'string' ? q : `${q.op}${q.name}${q.way ? `:${q.way}` : ''}`);
      const mix = Object.entries(a.mix ?? {}).map(([n, q]) => n + Math.round(q * 10)).join(' ');
      ctx.fillText(`${a.t.toFixed(1)}s  ${mix}  ${a.look.map(say).join(' ')}`, x + w / 2, y + h + 48, w - 10);
      told.push([a.t, on]);
    }
    return { url: c.toDataURL('image/png'), told: told.length };
  }, { plan, cols, most, w, h, r });
  fs.writeFileSync(`${OUT}/${name}.png`, Buffer.from(url.split(',')[1], 'base64'));
  console.log(`${OUT}/${name}.png`, told, 'pictures');
}
/** Pieces of songs as a film, with their sound: the line and what she makes of it stand beside her. `cuts`: plan.json:from:seconds:audio */
async function film(cuts) {
  const parts = [];
  for (const [i, cut] of cuts.entries()) {
    const [file, from, long, sound] = cut.split(':');
    const out = `${OUT}/part-${i}.mp4`;
    const ff = spawn('ffmpeg', ['-y', '-v', 'error', '-f', 'image2pipe', '-framerate', '30', '-c:v', 'mjpeg', '-i', '-', '-ss', from, '-t', long, '-i', sound, '-map', '0:v', '-map', '1:a', '-c:v', 'libx264', '-preset', 'slow', '-crf', '20', '-pix_fmt', 'yuv420p', '-af', `afade=in:d=0.3,afade=out:st=${long - 0.5}:d=0.5`, '-c:a', 'aac', '-b:a', '160k', '-shortest', out], { stdio: ['pipe', 'inherit', 'inherit'] });
    await page.evaluate(async ({ plan, from }) => {
      const { Dancer } = await import('./dance.js');
      const { music } = plan;
      const own = {};
      const rows = T.readRows(plan.raw ?? '').map((a) => ({ ...a, mix: T.readFeel(a.feel), look: a.look.map((l) => T.wardrobe.readLook(l, own)).filter(Boolean), tint: a.tint.length ? a.tint : null }));
      const score = new T.Score();
      score.set(music, rows, (at) => +at.slice(2));
      await T.fresh(118, ['#9fe8ff', '#b8a6ff', '#ff9ec7']);
      const v = T.v, tailor = v.painter.tailor;
      v.dancer = new Dancer();
      await v.dancer.repertoire.ready;
      v.dancer.learn(music);
      v.mood = 'dance';
      v.place(innerWidth / 2, innerHeight / 2 + 22, 80, true);
      const c = Object.assign(document.createElement('canvas'), { width: 1280, height: 720 }), ctx = c.getContext('2d');
      let t = from - 1.5, b = music.beats.beats.findLastIndex((q) => q <= t), now = null, tinted = -99;
      const B = music.beats, sig = T.sig;
      const step = async () => {
        while (B.beats[b + 1] <= t) v.beat(0.8, ++b % 4 === 0);
        const f = Math.floor(t * B.fps), l = music.lyrics.findLast((q) => q.t <= t);
        Object.assign(sig, { t, beat: b, phase: b < 0 ? 0 : Math.min(1, (t - B.beats[b]) / ((B.beats[b + 1] ?? t + 1) - B.beats[b])), energy: B.energy[f] ?? 0.5, bass: B.bass[f] ?? 0.5, mid: B.mid[f] ?? 0.5 });
        sig.lips ??= { k: 0, jaw: 0, width: 0, round: 0, teeth: 0, open: 0 };
        if (l) T.face.lipsAt(l, t, sig.lips);
        score.step(t, (act, wait, hold) => {
          const at = T.t + wait;
          if (act.mix) v.feel(act.mix, { at, hold });
          if (act.whole) v.wardrobe.become(act.look);
          else for (const [k, q] of (act.look ?? []).entries()) v.wardrobe.due.push({ at: at - 0.12 + k * 0.05, what: [q, hold] });
          if (act.tint && T.t - tinted > 12) (tinted = T.t), v.setPalette(act.tint);
          if (act.mix) now = { ...act, from: act.t };
        });
        score.early(t, (look, soon) => v.wardrobe.prepare(look, soon));
        T.step(1);
        t += 1 / 60;
        await null; await null;
        for (let n = 0; n < 200 && !tailor.waiting.length && [...tailor.drawings.values()].some((d) => d.placed && !d.ready); n++) await new Promise((ok) => setTimeout(ok, 1));
      };
      while (t < from) await step();
      const font = (s, k = 600) => (ctx.font = `${k} ${s}px "Noto Sans CJK KR", "Noto Sans KR", sans-serif`);
      let shown = null;
      window.picture = async () => {
        await step();
        await step();
        ctx.fillStyle = '#0d1020';
        ctx.fillRect(0, 0, 1280, 720);
        T.step(0);
        await T.shoot(ctx, 0, 0, 760, 720);
        ctx.textAlign = 'left';
        ctx.fillStyle = '#7f88b0';
        font(20, 400);
        ctx.fillText(`${music.title} · ${music.artist ?? ''}`, 780, 70, 480);
        const l = music.lyrics.findLast((q) => q.t <= t);
        if (l) {
          const words = T.wordsOf(l), on = words.findLastIndex((q) => q.t <= t);
          font(38);
          let x = 780, y = 270;
          for (const [i, q] of words.entries()) {
            const w = ctx.measureText(q.text).width;
            if (x + w > 1250) [x, y] = [780, y + 54];
            ctx.fillStyle = i === on ? '#ffd75e' : i < on ? '#e8ecff' : '#69719a';
            ctx.fillText(q.text, x, y);
            x += w + 12;
          }
        }
        if (now && now.t <= t) shown = now;
        if (shown) {
          ctx.globalAlpha = Math.max(0.55, 1 - (t - shown.t) * 0.4);
          font(28);
          ctx.fillStyle = '#ff9ec7';
          ctx.fillText(Object.entries(shown.mix).map(([n, q]) => `${KO[n] ?? n} ${Math.round(q * 10)}`).join('  '), 780, 500, 480);
          font(20, 400);
          ctx.fillStyle = '#9fe8ff';
          ctx.fillText((shown.look ?? []).map((q) => (typeof q === 'string' ? q : `${q.op}${q.name}${q.way ? `:${q.way}` : ''}${q.text ? ` "${q.text}"` : ''}`)).join('   '), 780, 540, 480);
          ctx.globalAlpha = 1;
        }
        font(18, 400);
        ctx.fillStyle = '#7f88b0';
        ctx.fillText(v.dancing ?? '', 780, 580, 480);
        return c.toDataURL('image/jpeg', 0.93);
      };
    }, { plan: JSON.parse(fs.readFileSync(file, 'utf8')), from: +from });
    for (let n = 0; n < long * 30; n++) {
      const url = await page.evaluate(() => window.picture());
      if (!ff.stdin.write(Buffer.from(url.split(',')[1], 'base64'))) await once(ff.stdin, 'drain');
    }
    ff.stdin.end();
    await once(ff, 'close');
    parts.push(out);
  }
  fs.writeFileSync(`${OUT}/parts.txt`, parts.map((p) => `file '${path.resolve(p)}'`).join('\n'));
  spawnSync('ffmpeg', ['-y', '-v', 'error', '-f', 'concat', '-safe', '0', '-i', `${OUT}/parts.txt`, '-c', 'copy', '-movflags', '+faststart', `${OUT}/character.mp4`], { stdio: 'inherit' });
  for (const p of [...parts, `${OUT}/parts.txt`]) fs.rmSync(p);
  console.log(`${OUT}/character.mp4`, fs.statSync(`${OUT}/character.mp4`).size);
}
await page.evaluate((ko) => { window.KO = ko; }, KO);
if (what === 'film') await film(process.argv.slice(4));
for (const file of process.argv.slice(4)) if (what === 'strip') await strip(file, path.basename(file, '.json').replace('plan', 'strip'));

if (!['strip', 'film'].includes(what)) for (const name of what === 'all' ? Object.keys(scenes) : what.split(',')) await scenes[name]();
await browser.close();
server.close();
if (errors.length) {
  console.log('PAGE ERRORS\n' + [...new Set(errors)].join('\n'));
  process.exit(1);
}
