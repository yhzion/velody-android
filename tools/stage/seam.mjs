// Measures every seam of the stage: what happens, frame by frame, wherever one thing on the screen becomes another.
//   node tools/stage/seam.mjs [--base http://127.0.0.1:8204] [--size 475x751] [--slow 4] [--quick] [--sheet scenario@ms[+frames[/every]]] [scenario ...]
// Inside the page every visible word, picture and Velody is sampled on each frame (place, size, real opacity). The picture
// itself is filmed at the same time and compared block by block. A seam is reported when something appears, vanishes,
// jumps or changes strength faster than any movement around it, when old and new text lie over each other, when the
// same words are seen twice, or when the screen is empty between two moments. Frames of every run stay in OUT.
import { createRequire } from 'module';
import fs from 'fs';
import os from 'os';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const CHROME = '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome';
const RECORDINGS = process.env.RECORDINGS || `${os.homedir()}/.local/share/velody/stage/recordings`;
const OUT = process.env.OUT || '/tmp/velody-seam';

const args = process.argv.slice(2);
const option = (name, or) => {
  const i = args.indexOf(`--${name}`);
  return i < 0 ? or : args.splice(i, 2)[1];
};
const BASE = option('base', 'http://127.0.0.1:8204');
const [W, H] = option('size', '475x751').split('x').map(Number);
const SLOW = Number(option('slow', 0));
const SHEET = option('sheet', '');
const QUICK = args.includes('--quick') && args.splice(args.indexOf('--quick'), 1).length > 0; // only the frame times, nothing is filmed

// ---------------------------------------------------------------- material for the scenarios

/** A recorded answer as [seconds, message]; long waits for the model are cut to `most` seconds. */
function recording(file, most = 0.9) {
  const rows = fs.readFileSync(`${RECORDINGS}/${file}`, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)).filter((m) => m.type !== 'say');
  let last = rows[0].dt;
  return rows.map(({ dt, ...m }) => {
    const gap = Math.min(dt - last, most);
    last = dt;
    return [gap, m];
  });
}
const cue = (xml, stream = 'x') => ({ type: 'cue', stream, xml });
const start = (id = 'x') => ({ type: 'stream', id, state: 'start' });
const end = (id = 'x') => ({ type: 'stream', id, state: 'end' });
const MOMENT = { type: 'moment' };
const app = (m) => ({ app: m });
const SCENE = '<cue id="scene" op="scene" palette="#0E2A3B #1F5A5E #E9B872 #F6E7C8 #D9694A" ink="#FFF6E2" bg="linear-gradient(180deg,#0E2A3B,#1F5A5E 62%,#C99A5B)"></cue>';
const DAWN = '<cue id="scene" op="scene" palette="#f7e6cf #e9a87c #c38d9e #41b3a3 #2b2d42" ink="#2b2d42" bg="linear-gradient(180deg,#f9efe2,#f2c6a0)"></cue>';
const LEAD = '<cue id="lead" layer="text" place="0.06 0.06 0.88 0.24"><style>h1{font:900 1em "Black Han Sans";margin:0}p{font:400 .3em "Gowun Dodum";margin:.3em 0 0}.is-in h1{animation:r .8s both}@keyframes r{from{opacity:0;transform:translateY(.4em)}}</style><h1>1,482.30원</h1><p>오늘 원달러 환율이에요</p></cue>';
const LEAD2 = '<cue id="lead" layer="text" place="0.06 0.06 0.88 0.24"><style>h1{font:900 1em "Do Hyeon";margin:0;color:#ffd166}p{font:400 .26em "Gowun Dodum";margin:.3em 0 0}</style><h1>1,482.30원</h1><p>어제보다 6원 올랐어요. 오늘 환율이에요</p></cue>';
const PANEL = (rich) => `<cue id="panel" layer="info" place="0.08 0.4 0.84 0.24"><style>.w{background:linear-gradient(120deg,#ffffff22,#ffffff0a);border:1px solid #ffffff44;border-radius:.8em;padding:.7em 1em;font:600 1em "Noto Sans KR"}b{color:var(--c3)}</style><div class="w">어제 <b>1,476.10원</b><br>${rich ? '한 주 전 <b>1,465.00원</b><br>한 달 최고 <b>1,488.20원</b>' : '한 주 전 <b>1,465.00원</b>'}</div></cue>`;
const ART = (n) => `<cue id="art" layer="art" place="0.1 0.66 0.8 0.3"><svg viewBox="0 0 300 200">${n
  ? '<circle cx="80" cy="90" r="46" fill="#E9B872"/><rect x="150" y="40" width="110" height="110" rx="24" fill="#D9694A"/><path d="M20 180 Q150 130 280 180" stroke="#F6E7C8" stroke-width="6" fill="none"/>'
  : '<circle cx="150" cy="100" r="70" fill="#E9B872"/><path d="M20 180 L280 180" stroke="#F6E7C8" stroke-width="6" fill="none"/>'}</svg></cue>`;
const picture = (id, key, place, css = '', film = '') => `<cue id="${id}" layer="art" place="${place}"><style>figure{border-radius:24px;${css}}</style><figure data-material="${key}"${film && ` data-film="${film}"`}></figure></cue>`;
const wave = (n, k) => Array.from({ length: 32 }, (_, i) => Math.sin(i * 0.7 + n * 0.5) * k);

const SCENARIOS = {
  // one answer after another, from recordings of the real model
  answers: async (s) => {
    for (const f of ['weather-130723-claude-opus-5-6.jsonl', 'ask-140031-claude-opus-5-6.jsonl', 'ask-132129-claude-opus-5-6.jsonl']) {
      s.mark(f.slice(0, 10));
      await s.send(MOMENT);
      for (const [gap, m] of recording(f)) await s.after(gap, m);
      await s.wait(2.2);
    }
  },
  // the richer second version of a cue, long after the first
  richer: async (s) => {
    for (const x of [SCENE, LEAD, PANEL(0), ART(0)]) await s.after(0.3, cue(x));
    await s.wait(1.6);
    s.mark('second versions');
    for (const x of [LEAD2, PANEL(1), ART(1)]) await s.after(0.5, cue(x));
    await s.wait(1.8);
  },
  // the second version while the first is still entering, and a third while the second transforms
  early: async (s) => {
    await s.send(cue(SCENE));
    for (const x of [LEAD, PANEL(0), ART(0)]) await s.after(0.02, cue(x));
    await s.wait(0.25);
    s.mark('second');
    for (const x of [LEAD2, PANEL(1), ART(1)]) await s.after(0.02, cue(x));
    await s.wait(0.4);
    s.mark('third');
    for (const x of [LEAD, PANEL(0), ART(0)]) await s.after(0.02, cue(x));
    await s.wait(1.8);
  },
  places: async (s) => {
    for (const x of [SCENE, LEAD, PANEL(1), ART(1)]) await s.after(0.2, cue(x));
    await s.wait(1.5);
    s.mark('patch');
    await s.send(cue('<cue id="panel" op="patch" place="0.3 0.72 0.66 0.2"></cue>'), cue('<cue id="art" op="patch" place="0 0.34 0.5 0.3"></cue>'), cue('<cue id="velody" op="velody" place="0.6 0.36 0.3 0.3"></cue>'));
    await s.wait(0.5);
    s.mark('patch again');
    await s.send(cue('<cue id="panel" op="patch" place="0.05 0.38 0.9 0.26"></cue>'), cue('<cue id="lead" op="patch" place="0.3 0.02 0.68 0.2" align="end start"></cue>'));
    await s.wait(1.6);
  },
  scenes: async (s) => {
    for (const x of [SCENE, LEAD, PANEL(1), ART(1)]) await s.after(0.2, cue(x));
    await s.wait(1.4);
    s.mark('dawn');
    await s.send(cue(DAWN));
    await s.wait(0.5);
    s.mark('back again');
    await s.send(cue(SCENE));
    await s.wait(2);
  },
  figures: async (s) => {
    await s.send(cue(SCENE), cue(picture('a', '8f96ab0c5167.jpg', '0.05 0.05 0.5 0.3')), cue(picture('f', 'pic-a5d5078ce49b.webp', '0.05 0.4 0.42 0.5', '', 'pic-a5d5078ce49b.webm')), cue(picture('s', '3d-test-helmet.glb', '0.5 0.4 0.45 0.4')));
    await s.wait(4.5);
    s.mark('move');
    await s.send(MOMENT, cue(SCENE), cue(picture('b', '8f96ab0c5167.jpg', '0.35 0.62 0.6 0.36', 'filter:saturate(.6)')), cue(picture('g', 'pic-a5d5078ce49b.webp', 'full', 'border-radius:0;-webkit-mask:linear-gradient(#000 60%,#0000)', 'pic-a5d5078ce49b.webm').replace('layer="art"', 'layer="back"')), cue(picture('t', '3d-test-helmet.glb', '0.05 0.08 0.4 0.3')));
    await s.wait(3);
  },
  fold: async (s) => {
    for (const [, m] of recording('ask-140031-claude-opus-5-6.jsonl')) await s.after(0.12, m);
    await s.wait(3);
    s.mark('unfold');
    await s.resize(932, 704);
    await s.wait(2);
    s.mark('fold');
    await s.resize(475, 751);
    await s.wait(2);
  },
  // what a phone has to carry at once: a painted film, twenty moving drawings and lyrics lighting up letter by letter
  heavy: async (s) => {
    const lyrics = Array.from({ length: 6 }, (_, i) => ({ t: i * 2.4 + 1, end: i * 2.4 + 3.2, text: '젖은 골목 끝에 켜진 작은 불빛' }));
    const beats = { fps: 30, tempo: 120, downbeatPhase: 0, beats: Array.from({ length: 40 }, (_, i) => i / 2), sections: [0], ...Object.fromEntries(['energy', 'bass', 'mid', 'high', 'onset'].map((k) => [k, Array.from({ length: 600 }, (_, i) => 0.5 + 0.4 * Math.sin(i / 5))])) };
    const drops = Array.from({ length: 20 }, (_, i) => `<g class="d" style="--d:${i * 0.17}s"><circle cx="${(i * 67) % 400}" cy="${(i * 131) % 600}" r="${6 + (i % 5) * 3}" fill="var(--c${(i % 5) + 1})"/></g>`).join('');
    await s.send(MOMENT, { type: 'data', key: 'music', value: { id: 'h', title: 'h', beats, lyrics } }, cue(SCENE.replace('ink=', 'camera="0.5" ink=')), cue(picture('world', 'pic-a5d5078ce49b.webp', 'full', 'border-radius:0', 'pic-a5d5078ce49b.webm').replace('layer="art"', 'layer="back"')),
      cue(`<cue id="rain" layer="art" place="full"><style>.d{animation:f 2.6s ease-in-out var(--d) infinite alternate}@keyframes f{to{transform:translate(18px,60px) scale(1.4)}}svg{opacity:calc(.6 + var(--pulse) * .4)}</style><svg viewBox="0 0 400 640">${drops}</svg></cue>`),
      cue('<cue id="velody" op="velody" place="0.3 0.66 0.4 0.24" mood="dance"></cue>'),
      ...lyrics.map((_, i) => cue(`<cue id="l${i}" line="${i}" at="line:${i}-0.15s" split="chars" layer="text" place="0.06 ${i % 2 ? 0.1 : 0.3} 0.88 0.26"><style>.u{font:900 1em "Black Han Sans";opacity:.35;transition:opacity .2s,transform .3s}.u.on{opacity:1;transform:translateY(-.08em)}</style><p>젖은 골목 끝에 켜진 작은 불빛</p></cue>`)));
    const t0 = Date.now();
    const clock = setInterval(() => s.send(app({ type: 'music', id: 'h', position: Date.now() - t0, playing: true })), 250);
    await s.wait(3);
    s.count();
    await s.wait(10);
    clearInterval(clock);
  },
  background: async (s) => {
    for (const [, m] of recording('ask-135910-claude-opus-5-6.jsonl')) await s.after(0.12, m);
    await s.wait(3);
    await s.send(app({ type: 'visible', on: false }));
    await s.wait(2.5);
    s.mark('returns');
    await s.send(app({ type: 'visible', on: true }));
    await s.wait(1.5);
  },
  hands: async (s) => {
    await s.send(start(), cue(SCENE));
    await s.after(0.5, cue(LEAD));
    for (const h of ['<cue op="hand" id="panel" place="0.08 0.4 0.84 0.24">a</cue>', '<cue op="hand" id="art" place="0.1 0.66 0.8 0.3">b</cue>', '<cue op="hand" id="velody" place="0.7 0.3 0.25 0.12">c</cue>']) await s.after(0.4, cue(h));
    await s.wait(3);
    await s.send(cue(ART(0)));
    await s.wait(2);
    await s.send(cue(PANEL(0)));
    await s.after(1, cue('<cue op="velody" id="velody" place="0.7 0.3 0.25 0.12" mood="happy"></cue>'));
    await s.after(0.6, cue(PANEL(1)), cue(ART(1)), end());
    await s.wait(2);
  },
  heard: async (s) => {
    let n = 0;
    const talk = setInterval(() => s.send(app({ type: 'voice', state: 'listening', mode: 'continuous', mic: 0.3 + 0.3 * Math.sin(n++ / 3), voice: 0, micWave: wave(n, 0.5), voiceWave: wave(n, 0) })), 33);
    for (const [gap, text] of [[0.2, '레서'], [0.3, '레서 판다'], [0.3, '레서판다는 겨울'], [0.4, '레서판다는 겨울에 모'], [0.3, '레서판다는 겨울에 뭐 먹고'], [0.4, '레서판다는 겨울에 뭘 먹고 살아?']]) await s.after(gap, app({ type: 'heard', text, seq: 1 }));
    await s.wait(0.8);
    clearInterval(talk);
    await s.send(app({ type: 'voice', state: 'thinking', mode: 'continuous', mic: 0, voice: 0, micWave: wave(0, 0), voiceWave: wave(0, 0) }));
    await s.wait(1.5);
    await s.send(MOMENT, start(), cue(SCENE), cue(LEAD));
    await s.after(0.8, cue(PANEL(1)), end());
    await s.wait(1);
    s.mark('over an answer');
    await s.send(app({ type: 'heard', text: '그러면 백 달러면 원화로 얼마야', seq: 2 }));
    await s.after(0.5, app({ type: 'heard', text: '그럼 100달러면 원화로 얼마야?', seq: 2 }));
    await s.wait(4);
  },
  song: async (s) => {
    const rows = recording('ask-134213-claude-opus-5-6.jsonl', 0);
    const song = rows.slice(rows.findIndex(([, m]) => m.type === 'data')).map(([, m]) => m).filter((m) => m.type !== 'play');
    await s.send(MOMENT, ...song);
    const t0 = Date.now();
    const at = (ms) => app({ type: 'music', id: 'song', position: ms, playing: true });
    const clock = setInterval(() => s.send(at(Date.now() - t0 + (Math.random() - 0.5) * 60)), 250);
    await s.wait(26);
    clearInterval(clock);
    s.mark('seek');
    await s.send(at(8000));
    await s.wait(2);
  },
};

// ---------------------------------------------------------------- the sampler that runs inside the page

function sampler(quick) {
  const rows = (window.__rows = []);
  const opacity = (el) => {
    let o = 1;
    for (let e = el; e && e.nodeType === 1 && o > 0.004; e = e.parentElement) {
      const cs = getComputedStyle(e);
      if (cs.visibility === 'hidden' && e === el) return 0;
      if (cs.display === 'none') return 0;
      o *= +cs.opacity;
    }
    return o;
  };
  const range = document.createRange();
  const round = (v) => Math.round(v * 10) / 10;
  window.__sample = (ts) => {
    const units = [];
    const add = (kind, label, cue, r, el) => {
      if (r.width < 1 || r.height < 1) return;
      const o = opacity(el);
      if (o > 0.02) units.push([kind, label, cue, round(r.left + r.width / 2), round(r.top + r.height / 2), round(r.width), round(r.height), Math.round(o * 100) / 100]);
    };
    for (const root of document.querySelectorAll('.cue, #heard')) {
      const c = [...__stage.cues].find(([, x]) => x.root === root);
      const name = `${c ? c[1].id : root.id || 'gone'}${root.matches('#heard') ? '' : `#${root.className.match(/\bq\d+/)?.[0]}`}`;
      const w = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      for (let n = w.nextNode(); n; n = w.nextNode()) {
        if (n.parentElement.closest('style')) continue;
        for (const m of n.textContent.matchAll(/\S+/g)) {
          range.setStart(n, m.index);
          range.setEnd(n, m.index + m[0].length);
          add('text', m[0], name, range.getBoundingClientRect(), n.parentElement);
        }
      }
      for (const f of root.querySelectorAll('[data-material]')) add('thing', f.dataset.material, name, f.getBoundingClientRect(), f);
    }
    const v = __stage.velodies.get('velody').pos;
    units.push(['velody', 'velody', '', round(v.x), round(v.y), round(v.r * 2), round(v.r * 2), 1]);
    rows.push({ ts, w: innerWidth, h: innerHeight, units });
  };
  const tick = (ts) => {
    if (quick) rows.push({ ts, w: innerWidth, h: innerHeight, units: [] });
    else __sample(ts);
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
}

// ---------------------------------------------------------------- judging

const near = (a, b) => Math.hypot(a[3] - b[3], a[4] - b[4]);
const visible = (u) => u[7] > 0.14;

/** The same words lying exactly on each other are one thing (a cross-fade in place). */
function fuse(units) {
  const out = [];
  for (const u of units) {
    // Two versions of the same word in the same spot are one thing seen through a cross-fade.
    const o = out.find((q) => q[1] === u[1] && q[0] === u[0] && Math.min(q[3] + q[5] / 2, u[3] + u[5] / 2) - Math.max(q[3] - q[5] / 2, u[3] - u[5] / 2) > 0.6 * Math.min(q[5], u[5]) && Math.abs(q[4] - u[4]) < 0.25 * Math.max(q[6], u[6]));
    if (o) {
      o[7] = 1 - (1 - o[7]) * (1 - u[7]);
      o[3] = u[3]; o[4] = u[4]; o[5] = u[5]; o[6] = u[6];
      o[2] = o[2] < u[2] ? o[2] : u[2];
    }
    else out.push([...u]);
  }
  return out;
}

function judge(rows, resizes) {
  const seams = [];
  const say = (row, kind, what, amount) => seams.push({ t: Math.round(row.t), kind, what, amount: Math.round(amount * 100) / 100 });
  let before = null;
  let speeds = new Map();
  let emptySince = null;
  for (const [n, row] of rows.entries()) {
    const units = fuse(row.units);
    const pace = before ? Math.max(1, (row.t - rows[n - 1].t) / 16.7) : 1;
    const folded = resizes.some((r) => r > (rows[n - 1]?.t ?? 0) - 40 && r <= row.t + 40);
    if (before && !folded) {
      const pool = [...before];
      const next = new Map();
      for (const u of units.sort((a, b) => b[7] - a[7])) {
        const mates = pool.filter((q) => q[0] === u[0] && q[1] === u[1] && (q[2] === u[2] || near(q, u) < 60)).sort((a, b) => near(a, u) - near(b, u));
        const o = mates[0];
        if (!o) {
          if (u[7] > 0.14 + 0.1 * pace) say(row, 'pops in', `${u[2]} ${u[1]}`, u[7]);
          continue;
        }
        pool.splice(pool.indexOf(o), 1);
        const d = near(o, u);
        const was = speeds.get(o) ?? 0;
        next.set(u, d / pace);
        const shown = Math.min(o[7], u[7]);
        if (shown > 0.1 && d / pace > 9 && d / pace > was * 2.2 + 7) say(row, 'jumps', `${u[2]} ${u[1]}`, d);
        if (shown > 0.1 && Math.abs(Math.log(u[6] / o[6])) / pace > 0.16) say(row, 'changes size', `${u[2]} ${u[1]}`, u[6] / o[6]);
        if (Math.abs(u[7] - o[7]) / pace > 0.2) say(row, u[7] > o[7] ? 'flashes in' : 'cuts out', `${u[2]} ${u[1]}`, u[7] - o[7]);
      }
      for (const o of pool) if (o[7] > 0.14 + 0.1 * pace) say(row, 'vanishes', `${o[2]} ${o[1]}`, o[7]);
      speeds = next;
    }
    // Words of different cues over each other, and the same word twice where one of the two is leaving.
    const text = units.filter((u) => u[0] === 'text' && u[7] > 0.25);
    for (const [i, a] of text.entries()) for (const b of text.slice(i + 1)) {
      if (a[2] === b[2]) continue;
      const x = Math.min(a[3] + a[5] / 2, b[3] + b[5] / 2) - Math.max(a[3] - a[5] / 2, b[3] - b[5] / 2);
      const y = Math.min(a[4] + a[6] / 2, b[4] + b[6] / 2) - Math.max(a[4] - a[6] / 2, b[4] - b[6] / 2) - 0.3 * Math.min(a[6], b[6]);
      if (x > 0 && y > 0 && x * y > 0.12 * Math.min(a[5] * a[6], b[5] * b[6])) say(row, 'lies over', `${a[2]} ${a[1]} / ${b[2]} ${b[1]}`, Math.min(a[7], b[7]));
      if (a[1] === b[1] && a[1].length > 1 && a[2].split('#')[0] === b[2].split('#')[0]) say(row, 'seen twice', `${a[2]} / ${b[2]} ${a[1]}`, Math.min(a[7], b[7]));
    }
    const matter = units.filter((u) => u[0] !== 'velody').reduce((s, u) => s + u[7], 0);
    if (matter < 0.3 && rows.slice(0, n).some((r) => r.units.some((u) => u[0] !== 'velody' && visible(u)))) emptySince ??= row;
    else if (emptySince) {
      if (row.t - emptySince.t > 50) say(emptySince, 'empty', 'nothing but Velody', row.t - emptySince.t);
      emptySince = null;
    }
    before = units;
  }
  return seams;
}

/** Block by block: a change that is large and far quicker than the frames around it. */
function judgePicture(frames, resizes, rows) {
  // Velody is judged by her own movement, so the blocks around her do not count
  const her = (t, k) => {
    const row = rows.reduce((a, b) => (Math.abs(b.t - t) < Math.abs(a.t - t) ? b : a));
    const [, , , x, y, d] = row.units.find((u) => u[0] === 'velody');
    const [bw, bh] = [row.w / 12, row.h / 18];
    return Math.hypot(((k % 12) + 0.5) * bw - x, (Math.floor(k / 12) + 0.5) * bh - y) < d * 1.1 + bh;
  };
  const seams = [];
  const change = frames.map((f, n) => (n ? f.blocks.map((v, k) => (v - frames[n - 1].blocks[k]) / Math.max(1, (f.t - frames[n - 1].t) / 16.7)) : f.blocks.map(() => 0)));
  const all = change.map((c) => Math.abs(c.reduce((a, b) => a + b, 0) / c.length));
  for (let n = 2; n < frames.length - 1; n++) {
    if (resizes.some((r) => Math.abs(r - frames[n].t) < 150)) continue;
    const hit = change[n].map((d, k) => [Math.abs(d), k]).filter(([d, k]) => d > 13 && d > 3 * Math.max(Math.abs(change[n - 1][k]), Math.abs(change[n + 1][k]), 1.5) && !her(frames[n].t, k));
    const whole = all[n];
    if (hit.length > 1 || (whole > 4 && whole > 2.5 * Math.max(all[n - 1], all[n + 1]))) {
      const [d, k] = hit.sort((a, b) => b[0] - a[0])[0] ?? [whole, 0];
      seams.push({ t: Math.round(frames[n].t), kind: 'picture cuts', what: `${hit.length} blocks, strongest at ${(k % 12) + 1}/12 across ${Math.floor(k / 12) + 1}/18 down, whole ${whole.toFixed(1)}`, amount: Math.round(d) });
    }
  }
  return seams;
}

// ---------------------------------------------------------------- running

const browser = await chromium.launch({ executablePath: CHROME, headless: true, args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization', '--mute-audio', '--autoplay-policy=no-user-gesture-required'] });
const desk = await browser.newPage();
await desk.setContent('<canvas></canvas>');

/** Mean brightness of 12 x 18 blocks of every filmed frame. */
const weigh = (jpegs) => desk.evaluate(async (list) => {
  const c = new OffscreenCanvas(12, 18);
  const g = c.getContext('2d', { willReadFrequently: true });
  g.imageSmoothingQuality = 'high';
  const out = [];
  for (const b of list) {
    const im = await createImageBitmap(await (await fetch(`data:image/jpeg;base64,${b}`)).blob());
    g.drawImage(im, 0, 0, 12, 18);
    const d = g.getImageData(0, 0, 12, 18).data;
    out.push(Array.from({ length: 216 }, (_, i) => Math.round((d[i * 4] * 0.3 + d[i * 4 + 1] * 0.59 + d[i * 4 + 2] * 0.11) * 10) / 10));
  }
  return out;
}, jpegs);

async function sheet(frames, from, count, every, path) {
  const at = Math.max(0, frames.findIndex((f) => f.t >= from));
  const list = frames.slice(at).filter((_, i) => i % every === 0).slice(0, count).map((f) => ({ b: f.b, t: Math.round(f.t) }));
  const png = await desk.evaluate(async (rows) => {
    const ims = await Promise.all(rows.map(async (f) => createImageBitmap(await (await fetch(`data:image/jpeg;base64,${f.b}`)).blob())));
    const cols = Math.min(rows.length, 6);
    const w = 300;
    const h = Math.round(w * Math.max(...ims.map((im) => im.height / im.width)));
    const c = new OffscreenCanvas(cols * w, Math.ceil(rows.length / cols) * h);
    const g = c.getContext('2d');
    ims.forEach((im, i) => {
      g.drawImage(im, (i % cols) * w, Math.floor(i / cols) * h, w - 2, ((w - 2) * im.height) / im.width);
      g.font = '14px sans-serif';
      g.fillStyle = '#0f0';
      g.fillText(`${rows[i].t}`, (i % cols) * w + 4, Math.floor(i / cols) * h + 14);
    });
    const buf = new Uint8Array(await (await c.convertToBlob({ type: 'image/png' })).arrayBuffer());
    let s = '';
    for (let i = 0; i < buf.length; i += 32768) s += String.fromCharCode(...buf.subarray(i, i + 32768));
    return btoa(s);
  }, list);
  fs.writeFileSync(path, Buffer.from(png, 'base64'));
}

async function run(name) {
  const page = await browser.newPage({ viewport: { width: W, height: H } });
  const log = new Set();
  page.on('pageerror', (e) => log.add(`PAGEERROR ${String(e.stack || e).slice(0, 300)}`));
  page.on('console', (m) => ['error', 'warning'].includes(m.type()) && !/GL Driver|GPU stall|youtube|postMessage/i.test(m.text()) && log.add(m.text().slice(0, 200)));
  await page.addInitScript(() => { window.velodyNative = { postMessage: (m) => (window.__native ??= []).push(JSON.parse(m)) }; });
  await page.goto(`${BASE}/?app=1`);
  await page.waitForTimeout(900);
  const cdp = await page.context().newCDPSession(page);
  if (SLOW) await cdp.send('Emulation.setCPUThrottlingRate', { rate: SLOW });
  const film = [];
  cdp.on('Page.screencastFrame', (f) => {
    film.push({ wall: f.metadata.timestamp * 1000, b: f.data });
    cdp.send('Page.screencastFrameAck', { sessionId: f.sessionId }).catch(() => {});
  });
  if (!QUICK) await cdp.send('Page.startScreencast', { format: 'jpeg', quality: 72, everyNthFrame: 1 });
  await page.evaluate(sampler, QUICK);
  const origin = await page.evaluate(() => performance.timeOrigin);
  const marks = [];
  const resizes = [];
  const clock = () => page.evaluate(() => performance.now());
  const s = {
    wait: (sec) => page.waitForTimeout(sec * 1000),
    send: (...list) => page.evaluate((all) => { for (const m of all) if (m.app) window.velody?.receive(m.app); else __stage.handle(m); }, list),
    after: async (sec, ...list) => {
      if (sec > 0.01) await s.wait(sec);
      await s.send(...list);
    },
    count: async () => (counted = await costs()), // from here on the main thread is billed
    mark: async (what) => marks.push([await clock(), what]),
    resize: async (width, height) => {
      resizes.push(await clock());
      await page.setViewportSize({ width, height });
      resizes.push(await clock());
    },
  };
  await cdp.send('Performance.enable');
  const costs = async () => Object.fromEntries((await cdp.send('Performance.getMetrics')).metrics.map((m) => [m.name, m.value]));
  let counted = await costs();
  const t0 = await clock();
  await SCENARIOS[name](s);
  const bill = await costs();
  const per = (name) => ((1000 * (bill[name] - counted[name])) / (60 * (bill.Timestamp - counted.Timestamp))).toFixed(1);
  const rows = (await page.evaluate(() => __rows)).map((r) => ({ ...r, t: r.ts - t0 }));
  await cdp.send('Page.stopScreencast');
  await page.close();
  const frames = film.map((f) => ({ t: f.wall - origin - t0, b: f.b })).filter((f) => f.t > -50);
  const lights = await weigh(frames.map((f) => f.b));
  frames.forEach((f, i) => (f.blocks = lights[i]));
  const cuts = resizes.map((r) => r - t0);
  const seams = [...judge(rows, cuts), ...judgePicture(frames, cuts, rows)].sort((a, b) => a.t - b.t);
  // One seam lasts for several frames: report it once, with its worst value.
  const told = new Map();
  for (const x of seams) {
    const key = `${x.kind} ${x.what.replace(/strongest.*/, '')}`;
    const o = told.get(key);
    if (o && x.t - o.last < 400) {
      o.last = x.t;
      o.frames++;
      if (Math.abs(x.amount) > Math.abs(o.amount)) o.amount = x.amount;
    } else told.set(o ? `${key}@${x.t}` : key, { ...x, last: x.t, frames: 1 });
  }
  const gaps = rows.slice(1).map((r, i) => r.t - rows[i].t).sort((a, b) => a - b);
  fs.mkdirSync(OUT, { recursive: true });
  fs.writeFileSync(`${OUT}/${name}.json`, JSON.stringify({ marks: marks.map(([t, w]) => [Math.round(t - t0), w]), rows, seams, times: frames.map((f) => Math.round(f.t)) }));
  const [who, when] = SHEET.split('@');
  if (who === name) {
    const [, from, count = 18, every = 1] = /^(\d+)(?:\+(\d+))?(?:\/(\d+))?$/.exec(when);
    await sheet(frames, +from, +count, +every, `${OUT}/${name}-${from}.png`);
  }
  console.log(`\n== ${name}: ${rows.length} frames sampled, ${frames.length} filmed, frame p50 ${gaps[gaps.length >> 1]?.toFixed(1)} p99 ${gaps[Math.floor(gaps.length * 0.99)]?.toFixed(1)} max ${gaps.at(-1)?.toFixed(1)} ms; ${marks.map(([t, w]) => `${w}@${Math.round(t - t0)}`).join(' ')}`);
  console.log(`  main thread per 60 Hz frame: ${per('TaskDuration')} ms (script ${per('ScriptDuration')}, style ${per('RecalcStyleDuration')}, layout ${per('LayoutDuration')})${QUICK ? '' : ', the sampler of this tool included'}`);
  for (const x of [...told.values()].slice(0, 40)) console.log(`  ${String(x.t).padStart(6)} ms  ${x.kind.padEnd(13)} ${String(x.amount).padStart(7)}  x${x.frames}  ${x.what}`);
  console.log(`  ${told.size} seams${log.size ? `\n  LOG ${[...log].join('\n  LOG ')}` : ''}`);
  return told.size;
}

let total = 0;
for (const name of args.length ? args : Object.keys(SCENARIOS)) total += await run(name);
console.log(`\n${total} seams in all`);
await browser.close();
