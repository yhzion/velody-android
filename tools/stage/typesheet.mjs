// Pictures of what letters can do: every behaviour in three moments, in one of the matters, as one PNG.
//   node tools/stage/typesheet.mjs <out.png> [--size 360x480] [--only drop,push] [--columns 3]
import { createRequire } from 'module';
import { createServer } from 'http';
import { execFileSync } from 'child_process';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
import { CPU, GPU, room } from './room.mjs';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const here = path.dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const option = (name, or) => {
  const i = args.indexOf(`--${name}`);
  return i < 0 ? or : args.splice(i, 2)[1];
};
const [W, H] = option('size', '360x480').split('x').map(Number);
const ONLY = option('only', '').split(',').filter(Boolean);
const ACROSS = Number(option('columns', 2));
const OUT = args[0];

// One line each: words with the second they are sung, what they are made of, how they behave, and the light they stand in.
export const SCENES = [
  { name: 'drop', text: '쿵 떨어진 [3|마음]', font: 'Black Han Sans', matter: 'clay', in: 'drop', set: 'fill', ink: '#ffe9d6', ground: '#7a2e1f', colors: ['#e4572e', '#ffb997', '#ffe0b5', '#f3a712', '#7a2e1f'], color: 2, box: '.07 .2 .86 .5' },
  { name: 'push', text: 'MOVE [2.2|OVER]', old: 'STAY', font: 'Anton', matter: 'print', in: 'push', set: 'fill', ink: '#14110f', ground: '#f2e9d8', colors: ['#e63946', '#2a9d8f', '#457b9d', '#f4a261', '#14110f'], box: '.06 .3 .88 .5' },
  { name: 'swing', text: '흔들리는 [1.6|나]', font: 'Do Hyeon', matter: 'metal', in: 'swing', ink: '#f2f4f8', ground: '#10131a', colors: ['#9fb4cf', '#5a7da8', '#e8c07a', '#ffffff', '#10131a'], box: '.1 .24 .8 .42' },
  { name: 'float', text: 'float [2|away]', font: 'Unbounded', weight: 700, matter: 'water', in: 'float', ink: '#dff6ff', ground: '#04263a', colors: ['#7fd8ff', '#1c7fb0', '#c6fff4', '#ffffff', '#04263a'], box: '.08 .26 .84 .36' },
  { name: 'magnet', text: '[2.4|끌려] 가', font: 'Gasoek One', matter: 'metal', in: 'magnet', set: 'fill', ink: '#ffe3ec', ground: '#25060f', colors: ['#ff3d6e', '#ffd1dc', '#ff8fab', '#ffffff', '#25060f'], color: 1, box: '.08 .3 .84 .42' },
  { name: 'blow', text: '바람에 [2|흩날려]', font: 'Gowun Batang', weight: 700, matter: 'paper', in: 'blow', ink: '#3a2b2f', ground: '#f6d9d5', colors: ['#d1495b', '#edae49', '#66a182', '#ffffff', '#3a2b2f'], box: '.08 .26 .84 .4' },
  { name: 'throw', text: '[2|던져] 버려', font: 'Bagel Fat One', matter: 'clay', in: 'throw', set: 'fill', ink: '#fffdf2', ground: '#1b4d3e', colors: ['#ffd23f', '#ee4266', '#3bceac', '#ffffff', '#1b4d3e'], color: 1, box: '.08 .22 .84 .42' },
  { name: 'shatter', text: 'break [1.7|me]', font: 'Rubik Mono One', matter: 'glass', in: 'shatter', set: 'fill', ink: '#e9fbff', ground: '#0c1826', colors: ['#a6ecff', '#5c8dff', '#ffffff', '#c2f5e9', '#0c1826'], box: '.08 .24 .84 .44' },
  { name: 'melt', text: '녹아 [2.2|내려]', font: 'Jua', matter: 'water', in: 'melt', set: 'fill', ink: '#fff0f6', ground: '#4a0d3a', colors: ['#ff6fb5', '#ffb3d9', '#ffe66d', '#ffffff', '#4a0d3a'], color: 1, box: '.1 .2 .8 .44' },
  { name: 'ribbon', text: '너에게로 이어진 길', font: 'Hahmlet', weight: 600, matter: 'ink', in: 'ribbon', path: 'M4 70 C22 10 40 14 52 50 S84 92 97 26', ink: '#1a1a2e', ground: '#e8edf0', colors: ['#1a1a2e', '#c0392b', '#34699a', '#ffffff', '#1a1a2e'], box: '.05 .22 .9 .5' },
  { name: 'inflate', text: '[2.4|두근] 두근', font: 'Dongle', weight: 700, matter: 'glass', in: 'inflate', set: 'fill', ink: '#ffffff', ground: '#d13b5e', colors: ['#ffd6e0', '#ff8fa3', '#ffffff', '#fff0f3', '#d13b5e'], box: '.08 .2 .84 .5' },
  { name: 'jamo', text: '한글이 [2|춤춰]', font: 'Gothic A1', weight: 800, matter: 'paper', in: 'jamo', set: 'fill', ink: '#fdf6e3', ground: '#264653', colors: ['#e9c46a', '#e76f51', '#2a9d8f', '#f4a261', '#264653'], box: '.08 .24 .84 .44' },
  { name: 'brush', text: '그리운 [2.4|이름]', font: 'East Sea Dokdo', matter: 'ink', in: 'brush', set: 'fill', ink: '#161616', ground: '#efe6d5', colors: ['#161616', '#7b2d26', '#5b5f5a', '#a3a380', '#161616'], box: '.08 .2 .84 .56' },
  { name: 'stretch', text: 'hold [2|on]', font: 'Bebas Neue', matter: 'chalk', in: 'stretch', set: 'fill', ink: '#f4f1de', ground: '#22332b', colors: ['#f4f1de', '#e07a5f', '#81b29a', '#f2cc8f', '#22332b'], box: '.1 .5 .8 .3' },
  { name: 'echo', text: '메아리', font: 'Noto Sans KR', weight: 700, matter: 'neon', in: 'echo', set: 'fill', ink: '#e8fbff', ground: '#08061a', colors: ['#38e1ff', '#ff3df0', '#8cff66', '#ffe14d', '#08061a'], color: 1, box: '.08 .14 .84 .24' },
  { name: 'moon', text: '[2.2|달]이 뜬다', signs: { 달: 'moon' }, font: 'Song Myung', matter: 'paper', in: 'from:bottom law:glide time:.9 see:0', out: 'float', set: 'fill', ink: '#f6edd2', ground: '#1c2541', colors: ['#f6e27a', '#5bc0be', '#3a506b', '#f6edd2', '#1c2541'], box: '.12 .18 .76 .5' },
  { name: 'stack', text: 'one more brick', font: 'Anton', matter: 'print', in: 'stack', set: 'stairs', ink: '#fff7e6', ground: '#c8553d', colors: ['#fff7e6', '#28282b', '#f28f3b', '#ffd5c2', '#c8553d'], box: '.08 .2 .84 .62' },
  { name: 'merge', text: '하나가 돼', font: 'Jua', matter: 'water', in: 'merge', set: 'fill', ink: '#eafff4', ground: '#0c3b2e', colors: ['#6ef3b5', '#ffe66d', '#4ecdc4', '#ffffff', '#0c3b2e'], color: 1, box: '.08 .26 .84 .4', at: [2.62, 4.7, 5.6] },
  { name: 'door', text: 'GO [1.8|IN]', font: 'Anton', matter: 'paper', in: 'stack', out: 'door:1', set: 'fill', ink: '#fff7e6', ground: '#28282b', colors: ['#f28f3b', '#c8553d', '#ffd5c2', '#ffffff', '#28282b'], color: 1, box: '.2 .2 .6 .6', at: [4.6, 5.3, 5.48] },
  { name: 'still', text: '아무 말 없이', font: 'Nanum Myeongjo', weight: 700, matter: 'ink', in: 'still', ink: '#2b2b2b', ground: '#e9e7e2', colors: ['#2b2b2b', '#8a8a8a', '#b5a48b', '#ffffff', '#2b2b2b'], box: '.32 .62 .36 .1' },
];

const scenes = ONLY.length ? SCENES.filter((s) => ONLY.includes(s.name)) : SCENES;
const shapes = (font, weight, text) => JSON.parse(execFileSync('/usr/bin/python3', ['-c', 'import sys, json\nsys.path.insert(0, sys.argv[1])\nimport glyphs\nprint(json.dumps(glyphs.letters(sys.argv[2], int(sys.argv[3]), sys.argv[4])))', path.join(here, '../../backend/stage'), font, String(weight), text], { maxBuffer: 1e8 }).toString());
for (const s of scenes) if (!(s.shapes = shapes(s.font, s.weight ?? 400, (s.text + (s.old ?? '')).replace(/[[\]|\d.]/g, '')))) throw new Error(`${s.font} cannot draw ${s.text}`);

const WEB = path.join(here, '../../backend/stage/web');
const server = createServer((q, r) => {
  const name = q.url.split('?')[0];
  if (name === '/') return r.writeHead(200, { 'content-type': 'text/html' }).end('<!doctype html><body style="margin:0"></body>');
  if (!fs.existsSync(WEB + name)) return r.writeHead(404).end();
  r.writeHead(200, { 'content-type': name.endsWith('.wasm') ? 'application/wasm' : 'text/javascript' }).end(fs.readFileSync(WEB + name));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true, args: room() ? GPU : CPU });
const rows = Math.ceil(scenes.length / ACROSS);
const page = await browser.newPage({ viewport: { width: ACROSS * (W * 3 + 24) + 24, height: rows * (H + 40) + 16 } });
page.on('pageerror', (e) => console.log('PAGE ERROR', String(e.stack || e).slice(0, 600)));
page.on('console', (m) => console.log(m.text().slice(0, 600)));
await page.goto(`http://127.0.0.1:${server.address().port}/`);
await page.evaluate(async ([scenes, W, H, ACROSS]) => {
  const { Letters, ready } = await import('./letters.js');
  const { spell } = await import('./spell.js');
  await ready();
  document.body.style.cssText = 'margin:0;background:#18181b;color:#ddd;font:13px system-ui';
  const hex = (c) => [1, 3, 5].map((i) => parseInt(c.slice(i, i + 2), 16) / 255);
  for (const [n, s] of scenes.entries()) {
    const box = document.createElement('div');
    box.style.cssText = `position:absolute;left:${24 + (n % ACROSS) * (W * 3 + 24)}px;top:${12 + Math.floor(n / ACROSS) * (H + 40)}px;width:${W * 3}px;height:${H + 28}px`;
    box.innerHTML = `<div style="height:22px">${s.name} · ${s.matter}</div>`;
    document.body.append(box);
    const L = new Letters({ canvas: document.createElement('canvas') });
    L.size({ w: W, h: H, floor: H, safe: { x: 0, y: 0, w: W, h: H }, dpr: 2 });
    L.light({ ink: hex(s.ink), ground: hex(s.ground), colors: s.colors.map(hex) });
    L.music({ beats: Array.from({ length: 40 }, (_, i) => 0.3 + i * 0.5), sections: [0], downbeats: Array.from({ length: 10 }, (_, i) => i * 4), fps: 10, bass: Array(300).fill(0.7) });
    L.learn(s.shapes);
    const cue = (text, extra) => {
      const t = document.createElement('template');
      t.innerHTML = `<cue font="${s.shapes.font}" matter="${s.matter}" place="${s.box}" ${extra}>${text.replace(/\[([\d.]+)\|([^\]]+)\]/g, (_, k, w) => `<b size="${k}" ${s.signs?.[w] ? `as="${s.signs[w]}"` : ''}>${w}</b>`)}</cue>`;
      return t.content.firstChild;
    };
    const line = (name, el, from, until) => {
      const c = spell(el);
      L.line(name, c, times(from, until, c.words.map((w) => w.text)));
    };
    const times = (from, until, words) => {
      let at = from;
      return { words: words.map((w) => {
        const t = at;
        at += 0.16 * w.length + 0.16;
        return { t, end: at - 0.1, chars: [...w].map((_, i) => t + i * 0.16) };
      }), until };
    };
    if (s.old) line('old', cue(s.old, 'in="drop" hold="" out="g:0,1 hop:0" set="fill"'), 0.7, 1.7);
    const start = 3;
    line('line', cue(s.text, `in="${s.in}" hold="${s.hold ?? s.in}" out="${s.out ?? s.in}" ${s.set ? `set="${s.set}"` : ''} ${s.path ? `path="${s.path}"` : ''} ${s.color ? `color="${s.color}"` : ''}`), start, 5);
    const { words } = L.type.order.at(-1);
    const big = words.reduce((a, b) => (b.size > a.size ? b : a)); // on its way, being read, and what becomes of it
    const last = L.type.order.at(-1);
    const shots = [s.at?.[0] ?? big.from + (Math.max(...big.letters.map((c) => c.T)) - big.from) * 0.5, s.at?.[1] ?? last.gone - 0.12, s.at?.[2] ?? last.gone + 0.55];
    L.move(0, 0);
    for (let i = 0; i < 900 && (L.jobs.size || L.fresh.length || [...L.type.order].some((l) => l.words.some((w) => w.letters.some((c) => c.glyph.slot < 0) || (w.sign && w.sign.slot < 0)))); i++) {
      L.move(0, 0);
      await new Promise((r) => setTimeout(r, 5));
    }
    let at = 0;
    for (const [i, t] of shots.entries()) {
      for (; at < t; at += 1 / 60) L.move(at, 0);
      L.move(t, 0);
      L.draw();
      const c = document.createElement('canvas');
      Object.assign(c, { width: W, height: H });
      c.style.cssText = `position:absolute;left:${i * W}px;top:24px`;
      const g = c.getContext('2d');
      const light = g.createRadialGradient(W * 0.4, H * 0.2, 0, W * 0.5, H * 0.5, H * 0.8);
      const lum = hex(s.ground).reduce((a, b) => a + b) / 3;
      g.fillStyle = s.ground;
      g.fillRect(0, 0, W, H);
      light.addColorStop(0, lum > 0.5 ? '#ffffff66' : '#ffffff1c');
      light.addColorStop(1, '#00000038');
      g.fillStyle = light;
      g.fillRect(0, 0, W, H);
      g.drawImage(L.canvas, 0, 0, W, H);
      box.append(c);
    }
    L.gl.getExtension('WEBGL_lose_context')?.loseContext();
  }
}, [scenes, W, H, ACROSS]);
await page.screenshot({ path: OUT });
await browser.close();
server.close();
