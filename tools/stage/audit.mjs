// Measures what really appears on the generated screen. Nothing about its look is preset, so nothing here knows what it
// should look like: only whether a person can read it, whether it moves without breaking, and whether it is all there.
//
//   node tools/stage/audit.mjs [--base http://127.0.0.1:8122] [--out /tmp/audit] [--vp land,port] [--only weather,sea/whale]
//                              [--model provider/name] [--jobs 2] [--secs 60]
//   node tools/stage/audit.mjs --replay a.jsonl,b.jsonl     the same measurements on recordings, one after another
//   (with --once every sequence is asked on one of the two screens only)
//   node tools/stage/audit.mjs --walls                      hostile fragments: nothing foreign is asked for, no script runs
//   node tools/stage/audit.mjs --prove                      injects known defects and checks that each one is found
//
// Writes <out>/audit.json, and for every request <name>.jpg (contact sheet, time from left to right), <name>-final.jpg,
// <name>-findings.jpg (what each finding looked like) and <name>.jsonl (every message, replayable).
import { createRequire } from 'module';
import fs from 'fs';
import os from 'os';
import path from 'path';

const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const HERE = path.dirname(new URL(import.meta.url).pathname);
const args = Object.fromEntries(process.argv.slice(2).join('\n').split(/(?:^|\n)--/).filter(Boolean).map((a) => {
  const [k, ...v] = a.split('\n');
  return [k, v.join(' ') || true];
}));
const BASE = String(args.base || 'http://127.0.0.1:8122').replace(/\/$/, '');
const OUT = String(args.out || '/tmp/audit');
const VIEWS = { land: { width: 932, height: 704 }, port: { width: 475, height: 751 } };
const DPR = 2;
const PACE = 500; // ms between full frames
const SETTLE = 5000; // ms watched after an answer is complete
const SINGING = 45000; // ms watched of a song
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const LIMITS = {
  smallText: 13, // css px
  largeText: 24, // from here on 3:1 is enough, below it 4.5:1
  decoration: 0.35, // fainter text is ornament for everything but contrast
  firstSeen: 6, // s until the answer can be read
  complete: 45, // s until the last cue
  longFrame: 100, // ms
  fps: 45,
  usedShare: 0.1,
};

// ------------------------------------------------------------------ in the page

/** Lives in the audited page. Reads what is visible; never changes it. */
function eyes() {
  const ids = new WeakMap();
  let serial = 0;
  const idOf = (o) => ids.get(o) ?? (ids.set(o, ++serial), serial);
  const ticks = [];
  const slow = [];
  const tick = (ts) => (ticks.push(ts), requestAnimationFrame(tick));
  requestAnimationFrame(tick);
  new PerformanceObserver((l) => {
    for (const e of l.getEntries()) {
      const end = e.startTime + e.duration;
      const layout = e.styleAndLayoutStart ? end - e.styleAndLayoutStart : 0;
      slow.push({ t: performance.timeOrigin + e.startTime, ms: Math.round(e.duration), layout: Math.round(layout),
        script: Math.round(e.scripts.reduce((a, s) => a + s.duration, 0)) });
    }
  }).observe({ type: 'long-animation-frame' });
  // elementsFromPoint then reports paint order and clipping for everything, not only for what can be touched.
  addEventListener('DOMContentLoaded', () => document.head.append(Object.assign(document.createElement('style'), {
    textContent: '*{pointer-events:auto!important} svg text,svg text *{pointer-events:all!important}' })));

  const pixel = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
  const colors = new Map();
  const rgba = (css) => {
    if (!colors.has(css)) {
      pixel.canvas.width = pixel.canvas.height = 1;
      pixel.fillStyle = css;
      pixel.fillRect(0, 0, 1, 1);
      const [r, g, b, a] = pixel.getImageData(0, 0, 1, 1).data;
      colors.set(css, [r, g, b, a / 255]);
    }
    return colors.get(css);
  };
  const ink = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
  const inks = new Map();
  document.fonts.addEventListener('loadingdone', () => inks.clear()); // measured with a stand-in face until now
  /** Where glyphs really are inside their line box (in em), and how many device pixels they paint. */
  function inkOf(text, font, px) {
    const size = Math.max(8, Math.min(72, Math.round((px * devicePixelRatio) / 4) * 4));
    const key = `${font}|${size}|${text}`;
    if (!inks.has(key)) {
      const s = text.length > 40 ? text.slice(0, 40) : text;
      const set = () => (ink.font = font.replace('SIZE', `${size}px`));
      set();
      const m = ink.measureText(s);
      ink.canvas.width = Math.ceil(m.width + size);
      ink.canvas.height = Math.ceil(size * 2.4);
      set();
      ink.fillText(s, size / 2, size * 1.5);
      const d = ink.getImageData(0, 0, ink.canvas.width, ink.canvas.height).data;
      let n = 0;
      for (let i = 3; i < d.length; i += 4) if (d[i] > 12) n++;
      inks.set(key, { fa: m.fontBoundingBoxAscent / size, fd: m.fontBoundingBoxDescent / size, a: m.actualBoundingBoxAscent / size,
        d: m.actualBoundingBoxDescent / size, area: (n * (text.length / s.length)) / (size * size) });
    }
    return inks.get(key);
  }

  const chainOf = (memo) => function chain(el) {
    if (!el || el === document.documentElement) return { a: 1, rot: 0, k: 1, tinted: false };
    let c = memo.get(el);
    if (c) return c;
    const p = chain(el.parentElement);
    const s = getComputedStyle(el);
    let { rot, k } = p;
    if (s.transform !== 'none') {
      const m = new DOMMatrixReadOnly(s.transform);
      rot += Math.atan2(m.b, m.a);
      k *= Math.sqrt(Math.abs(m.a * m.d - m.b * m.c));
    }
    if (s.rotate !== 'none') rot += (parseFloat(s.rotate) * Math.PI) / 180;
    if (s.scale !== 'none') k *= parseFloat(s.scale);
    const tinted = p.tinted || s.mixBlendMode !== 'normal' || /url|bright|invert|hue|satur|contrast|gray|sepia/.test(s.filter);
    memo.set(el, (c = { a: p.a * parseFloat(s.opacity), rot, k, tinted }));
    return c;
  };

  function blockOf(el) {
    const t = el.closest('text');
    if (t) return t;
    while (el.parentElement && (/^(inline|contents)$/.test(getComputedStyle(el).display) || el.matches('.u,v-w'))) el = el.parentElement;
    return el;
  }

  const SKIP = 'style,script,noscript,title,desc,defs,#sheet,#hud,#heard,option';
  const zoneOf = (el) => (el.closest('[data-layer]') ? 'stage' : el.closest('#stage') ? 'velody' : 'chrome');

  /** Every visible text as blocks of lines, with real ink boxes. */
  function texts(chain) {
    const blocks = new Map();
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      if (!n.textContent.trim()) continue;
      const el = n.parentElement;
      if (el.closest(SKIP)) continue;
      const cs = getComputedStyle(el);
      if (cs.visibility !== 'visible') continue;
      const c = chain(el);
      if (c.a < 0.05) continue;
      const svg = el instanceof SVGElement;
      const outlined = svg && cs.fill === 'none';
      const paint = svg ? (outlined ? cs.stroke : cs.fill) : cs.webkitTextFillColor;
      const flat = !/url|none/.test(paint) && !c.tinted ? rgba(paint) : null;
      const color = flat && flat[3] > 0.02 ? flat : null; // null: a gradient or a blend, only the pixels know
      const k = svg ? Math.sqrt(Math.abs(((m) => m.a * m.d - m.b * m.c)(el.getScreenCTM() ?? new DOMMatrix()))) : c.k;
      const size = parseFloat(cs.fontSize) * k;
      const font = `${cs.fontStyle} ${cs.fontWeight} SIZE ${cs.fontFamily}`;
      const upright = Math.abs(Math.sin(c.rot)) < 0.05 && cs.writingMode === 'horizontal-tb' && !el.closest('textPath');
      const text = cs.textTransform === 'uppercase' ? n.textContent.toUpperCase() : n.textContent;
      const m = inkOf(text.trim(), font, size);
      const pieces = [];
      if (upright) {
        range.selectNodeContents(n);
        for (const q of range.getClientRects()) {
          if (q.width < 1) continue;
          // A face the canvas does not resolve like the page does has other metrics: then the usual place of a baseline.
          const same = Math.abs(q.height / size - m.fa - m.fd) < 0.08;
          const base = q.top + (same ? m.fa * size : q.height * 0.8);
          pieces.push({ x: q.left, y: base - m.a * size, r: q.right, b: base + m.d * size, s: text.trim() });
        }
      } else {
        for (let i = 0; i < n.length; i++) {
          if (!n.data[i].trim()) continue;
          range.setStart(n, i);
          range.setEnd(n, i + 1);
          const q = range.getBoundingClientRect();
          const lose = (Math.min(q.width, q.height) * 0.14);
          if (q.width) pieces.push({ x: q.left + lose, y: q.top + lose, r: q.right - lose, b: q.bottom - lose, s: n.data[i] });
        }
      }
      if (!pieces.length) continue;
      const block = blockOf(el);
      if (!blocks.has(block)) {
        const cue = block.closest('.cue');
        blocks.set(block, { el: block, id: idOf(block), cue: cue?.dataset.cue ?? null, layer: block.closest('[data-layer]')?.dataset.layer ?? null,
          zone: zoneOf(block), old: old.has(cue ?? block), s: '', runs: new Map() });
      }
      const b = blocks.get(block);
      b.s += (n.previousSibling?.nodeType === 1 && b.s && !el.matches('.u,v-w') ? ' ' : '') + n.textContent;
      const alpha = c.a * (color ? color[3] * (svg ? parseFloat(outlined ? cs.strokeOpacity : cs.fillOpacity) : 1) : 1);
      const key = `${color}|${Math.round(size)}|${alpha.toFixed(1)}|${upright}`;
      if (!b.runs.has(key)) b.runs.set(key, { color: color?.slice(0, 3) ?? null, size, alpha, bold: cs.fontWeight >= 600, upright, pieces: [] });
      const long = pieces.reduce((q, p) => q + p.r - p.x, 0);
      for (const p of pieces) b.runs.get(key).pieces.push({ ...p, el, area: (m.area * (size * devicePixelRatio) ** 2 * (p.r - p.x)) / long });
    }
    return blocks;
  }

  /** Pieces of one style that stand next to each other on one line are one line. */
  function linesOf(run) {
    const lines = [];
    for (const p of run.pieces) {
      const last = lines[lines.length - 1];
      const mid = (p.y + p.b) / 2;
      if (last && run.upright && mid > last.y && mid < last.b && p.x - last.r < run.size * 0.9 && p.x > last.x) {
        Object.assign(last, { r: Math.max(last.r, p.r), y: Math.min(last.y, p.y), b: Math.max(last.b, p.b) });
        last.area += p.area;
        last.parts.push(p);
        if (last.s !== p.s) last.s += ` ${p.s}`;
      } else lines.push({ x: p.x, y: p.y, r: p.r, b: p.b, area: p.area, s: p.s, parts: [p] });
    }
    return lines;
  }

  const GEOMETRY = new Set(['path', 'circle', 'ellipse', 'rect', 'polygon']);
  /** What this element puts in front of things behind it, or null when one can see through it. */
  function solidOf(el, chain, x, y) {
    if (el.localName === 'canvas') { // she is painted on one canvas for the whole stage: only where she is does it hide anything
      if (el.id === 'solids') return null;
      return [...(window.__stage?.velodies?.values() ?? [])].some((v) => Math.hypot(v.pos.x - x, v.pos.y - y) < v.pos.r * 0.85) ? 'velody' : null;
    }
    const a = chain(el).a;
    if (a < 0.6) return null;
    const tag = el.localName;
    if (tag === 'iframe') return 'video';
    if (tag === 'video') return el.readyState > 1 ? 'film' : null;
    if (tag === 'img') return el.complete && el.naturalWidth && !/\.png$/.test(el.src) ? 'picture' : null;
    const cs = getComputedStyle(el);
    if (GEOMETRY.has(tag)) {
      return /^rgb|^#/.test(cs.fill) && rgba(cs.fill)[3] * cs.fillOpacity * a > 0.6 ? 'shape' : null;
    }
    return el instanceof HTMLElement && rgba(cs.backgroundColor)[3] * a > 0.6 ? 'panel' : null;
  }

  /** The part of a line that its own boxes let through. */
  function shownPart(l, el) {
    let { x, y, r, b } = l;
    for (let e = el; e && !e.matches('.cue'); e = e.parentElement) {
      if (!(e instanceof HTMLElement) || getComputedStyle(e).overflowX === 'visible') continue;
      const q = e.getBoundingClientRect();
      [x, y, r, b] = [Math.max(x, q.left), Math.max(y, q.top), Math.min(r, q.right), Math.min(b, q.bottom)];
    }
    return r > x && b > y ? { x, y, w: r - x, h: b - y } : { x: l.x, y: l.y, w: 0, h: 0 };
  }

  const inView = (x, y) => x >= 0 && y >= 0 && x < innerWidth && y < innerHeight;
  function reach(line, block, chain) {
    const first = line.parts[0];
    const last = line.parts[line.parts.length - 1];
    const mid = line.parts[line.parts.length >> 1];
    const cx = (mid.x + mid.r) / 2;
    const spots = [[first.x + 2, (first.y + first.b) / 2, first], [cx, (mid.y + mid.b) / 2, mid], [last.r - 2, (last.y + last.b) / 2, last],
      [cx, mid.y + (mid.b - mid.y) * 0.14, mid], [cx, mid.y + (mid.b - mid.y) * 0.86, mid]];
    let cut = 0;
    let over = null;
    let covered = 0;
    for (const [x, y, p] of spots) {
      if (!inView(x, y)) continue;
      const pile = document.elementsFromPoint(x, y);
      const i = pile.findIndex((e) => e === p.el || p.el.contains(e));
      if (i < 0) cut++;
      for (const e of pile.slice(0, Math.max(0, i))) {
        const what = !block.contains(e) && !e.contains(p.el) ? solidOf(e, chain, x, y) : null;
        if (what) {
          covered++;
          over = { what, cue: e.closest('.cue')?.dataset.cue ?? null };
          break;
        }
      }
    }
    return { cut, over: covered >= 2 ? over : null };
  }

  function velody(chain) {
    const v = window.__stage?.velodies?.get?.('velody')?.pos;
    if (!v) return null;
    let hidden = 0;
    let by = null;
    for (const [dx, dy] of [[0, 0], [-0.4, 0], [0.4, 0], [0, -0.4], [0, 0.4]]) {
      const x = v.x + dx * v.r;
      const y = v.y + dy * v.r;
      if (!inView(x, y)) {
        hidden++;
        by ??= { what: 'edge', cue: null };
        continue;
      }
      for (const e of document.elementsFromPoint(x, y)) {
        const what = solidOf(e, chain, x, y);
        if (what === 'velody' || zoneOf(e) === 'velody' && e.closest('svg')) break;
        if (what) {
          hidden++;
          by = { what, cue: e.closest('.cue')?.dataset.cue ?? null };
          break;
        }
      }
    }
    return { x: v.x, y: v.y, r: v.r, hidden, by };
  }

  let old = new WeakSet(); // blocks and cue roots of the previous answer
  let seenAt = null;
  let watching = 0;
  const roots = () => [...document.querySelectorAll('.cue')];
  const rectOf = (el) => ((q) => [q.left, q.top, q.width, q.height].map(Math.round))(el.getBoundingClientRect());
  const cornerOf = (el) => ((q) => [q.left, q.top])(el.getBoundingClientRect());
  /** Where the picture itself is: inside its box it may be letterboxed. */
  function paintedRect(f, img) {
    const box = rectOf(f);
    const film = f.querySelector('video');
    if (!img?.naturalWidth || film?.readyState > 1 || getComputedStyle(img).objectFit !== 'contain') return box;
    const [x, y, w, h] = rectOf(img);
    const k = Math.min(w / img.naturalWidth, h / img.naturalHeight);
    const [pw, ph] = [img.naturalWidth * k, img.naturalHeight * k];
    return [x + (w - pw) / 2, y + (h - ph) / 2, pw, ph].map(Math.round);
  }
  let last = [];

  window.__eyes = {
    /** From now on whatever is on screen belongs to the past. */
    mark() {
      const chain = chainOf(new Map());
      const seen = [...texts(chain).values()].filter((b) => b.zone !== 'chrome');
      old = new WeakSet([...seen.map((b) => b.el), ...roots()]);
      seenAt = null;
      clearInterval(watching);
      watching = setInterval(() => {
        const c = chainOf(new Map());
        // A video, a picture or a thing that was asked for is an answer without any words.
        const thing = [...document.querySelectorAll('.cue:not([data-cue^="__"]) [data-material]')].some((f) => !old.has(f.closest('.cue')) && f.closest('[data-layer]').dataset.layer !== 'back'
          && c(f).a > 0.5 && f.querySelector('img')?.naturalWidth > 0);
        if (thing) {
          seenAt = performance.timeOrigin + performance.now();
          clearInterval(watching);
          return;
        }
        for (const b of texts(c).values()) {
          if (b.zone !== 'stage' || b.old) continue;
          if ([...b.runs.values()].some((r) => r.alpha > 0.5)) {
            seenAt = performance.timeOrigin + performance.now();
            clearInterval(watching);
            return;
          }
        }
      }, 100);
      return seen.map((b) => b.s.replace(/\s+/g, ' ').trim());
    },
    look() {
      const t = performance.timeOrigin + performance.now();
      const chain = chainOf(new Map());
      last = [];
      const out = [];
      for (const b of texts(chain).values()) {
        const lines = [];
        for (const run of b.runs.values()) {
          for (const l of linesOf(run)) {
            lines.push({ s: l.s.replace(/\s+/g, ' ').slice(0, 80), x: l.x, y: l.y, w: l.r - l.x, h: l.b - l.y, shown: shownPart(l, l.parts[0].el), area: l.area, color: run.color, size: run.size,
              bold: run.bold, alpha: run.alpha, upright: run.upright, from: cornerOf(l.parts[0].el), ...reach(l, b.el, chain) });
            last.push(l.parts[0].el);
          }
        }
        out.push({ id: b.id, cue: b.cue, layer: b.layer, zone: b.zone, old: b.old, s: b.s.replace(/\s+/g, ' ').trim(), lines });
      }
      const media = [...document.querySelectorAll('.cue [data-material]')].map((f) => {
        const img = f.querySelector('img');
        return { key: f.dataset.material, cue: f.closest('.cue').dataset.cue, layer: f.closest('[data-layer]').dataset.layer, at: paintedRect(f, img), a: chain(f).a, old: old.has(f.closest('.cue')),
          loaded: !!img?.complete && img.naturalWidth > 0 || f.classList.contains('solid') };
      });
      const art = roots().filter((r) => old.has(r) && r.querySelector('svg,[data-material]') && chain(r.firstElementChild?.nextElementSibling ?? r.firstElementChild ?? r).a > 0.12)
        .map((r) => ({ cue: r.dataset.cue, at: rectOf(r) }));
      return { t, texts: out, media, art, velody: velody(chain), cues: roots().length, players: [...document.querySelectorAll('#players > div')].map(rectOf),
        video: window.__stage?.video?.state ?? null, ms: performance.timeOrigin + performance.now() - t };
    },
    /** The same lines a moment later: what has moved cannot be measured against this frame. */
    still: () => last.map(cornerOf),
    seenAt: () => seenAt,
    /** Rules the stream wrote that style nothing at all: the model meant something that nobody sees. */
    lostStyles() {
      const lost = [];
      for (const sheet of document.adoptedStyleSheets) {
        const rules = [...sheet.cssRules].filter((q) => q.selectorText && !/\.(is-(in|out|now)|on)\b|:(hover|active)/.test(q.selectorText));
        const holder = document.querySelector(`.${/\.(q\d+)/.exec(rules[0]?.selectorText)?.[1] ?? 'none'}`);
        if (!holder || old.has(holder)) continue;
        const dead = rules.filter((q) => !document.querySelector(q.selectorText.replace(/::[\w-]+/g, '')));
        if (dead.length) lost.push({ cue: holder.dataset.cue ?? 'velody', dead: dead.length, all: rules.length, example: dead[0].selectorText, at: rectOf(holder) });
      }
      return lost;
    },
    frames: (since) => ({ ticks: ticks.map((x) => x + performance.timeOrigin).filter((x) => x >= since), slow: slow.filter((x) => x.t >= since) }),
  };
}

// ------------------------------------------------------------------ the darkroom: a second page that only does pixel work

function darkroom() {
  const lin = Float32Array.from({ length: 256 }, (_, i) => ((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))(i / 255));
  const lum = (r, g, b) => 0.2126 * lin[r | 0] + 0.7152 * lin[g | 0] + 0.0722 * lin[b | 0];
  const ratio = (a, b) => (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
  const bitmap = async (b64) => createImageBitmap(await (await fetch(`data:image/jpeg;base64,${b64}`)).blob());
  const board = (w, h) => new OffscreenCanvas(w, h).getContext('2d', { willReadFrequently: true });
  const encode = async (ctx, quality = 0.86) => {
    const bytes = new Uint8Array(await (await ctx.canvas.convertToBlob({ type: 'image/jpeg', quality })).arrayBuffer());
    let s = '';
    for (let i = 0; i < bytes.length; i += 32768) s += String.fromCharCode(...bytes.subarray(i, i + 32768));
    return btoa(s);
  };

  const LOWER = 0.33; // a third of the surroundings may be worse: counters of small glyphs always are
  /** Contrast of a line against the pixels around its glyphs: the glyphs are the pixels most like the text colour, as many
   *  as this text in this font paints; everything else in the box is what the eye has to tell it from. */
  function contrast(px, W, H, l, dpr) {
    const pad = Math.min(8, l.size * 0.12) * dpr;
    const x0 = Math.max(0, Math.round(l.x * dpr - pad));
    const y0 = Math.max(0, Math.round(l.y * dpr - pad));
    const x1 = Math.min(W, Math.round((l.x + l.w) * dpr + pad));
    const y1 = Math.min(H, Math.round((l.y + l.h) * dpr + pad));
    const total = (x1 - x0) * (y1 - y0);
    if (total < 60) return null;
    const step = Math.max(1, Math.floor(Math.sqrt(total / 24000)));
    const cols = Math.ceil((x1 - x0) / step);
    const L = [];
    const R = [];
    for (let y = y0; y < y1; y += step) {
      for (let x = x0; x < x1; x += step) {
        const i = (y * W + x) * 4;
        const [r, g, b] = [px[i], px[i + 1], px[i + 2]];
        const p = lum(r, g, b);
        L.push(p);
        if (l.color) {
          const a = l.alpha;
          R.push(ratio(p, lum(l.color[0] * a + r * (1 - a), l.color[1] * a + g * (1 - a), l.color[2] * a + b * (1 - a))));
        }
      }
    }
    const share = Math.min(0.75, l.area / total);
    if (!l.color) { // two groups of brightness, the smaller one of the expected size is the text
      L.sort((a, b) => a - b);
      const n = Math.max(1, Math.round(L.length * share * 0.6));
      const mean = (a) => a.reduce((q, v) => q + v, 0) / a.length;
      const mid = L[L.length >> 1];
      const [lo, hi] = [mean(L.slice(0, n)), mean(L.slice(-n))];
      return { low: Math.max(ratio(lo, mid), ratio(hi, mid)), mid: null, painted: 1 };
    }
    // Like-coloured pixels joined to the edge of the box are background; with an outline or a shadow the glyphs stay apart.
    const like = Uint8Array.from(R, (v) => (v < 1.35 ? 1 : 0));
    const reached = [];
    const visit = (i) => like[i] === 1 && ((like[i] = 2), reached.push(i));
    for (let i = 0; i < R.length; i++) if (i < cols || i >= R.length - cols || i % cols === 0 || i % cols === cols - 1) visit(i);
    while (reached.length) {
      const i = reached.pop();
      if (i % cols) visit(i - 1);
      if (i % cols < cols - 1) visit(i + 1);
      visit(i - cols);
      visit(i + cols);
    }
    const painted = like.reduce((n, v) => n + (v > 0), 0) / R.length / share;
    const apart = like.reduce((n, v) => n + (v === 1), 0) / R.length / share;
    let rest;
    if (apart > 0.4 && apart < 1.3) { // the words stand out: the clearest ring around them decides, so a thin outline counts
      const reach = Math.max(3, Math.round((l.size * 0.1 * dpr) / step));
      const edge = step > 1 ? 1 : 2; // softened edges of the glyphs are neither text nor background
      const rings = Array.from({ length: reach + 1 }, () => []);
      for (let i = 0; i < R.length; i++) {
        if (like[i]) continue;
        let near = Infinity;
        for (let dy = -reach; dy <= reach; dy++) {
          for (let dx = -reach; dx <= reach; dx++) {
            const x = (i % cols) + dx;
            if (x >= 0 && x < cols && like[i + dy * cols + dx] === 1) near = Math.min(near, Math.max(Math.abs(dx), Math.abs(dy)));
          }
        }
        if (near > edge && near <= reach) rings[near].push(R[i]);
      }
      const lower = (q) => q[Math.floor(q.length * LOWER)];
      rest = rings.filter((q) => q.length > 20).map((q) => q.sort((a, b) => a - b)).sort((a, b) => lower(b) - lower(a))[0];
    }
    rest ??= R.sort((a, b) => a - b).slice(Math.min(R.length - 8, Math.round(R.length * share)));
    return { low: rest[Math.floor(rest.length * LOWER)], mid: rest[rest.length >> 1], painted, apart };
  }

  /** Cells of 16 css px in which anything at all can be seen, Velody herself not counted. */
  function used(px, W, H, dpr, v) {
    const cell = 16 * dpr;
    let on = 0;
    let all = 0;
    for (let y = 0; y + cell <= H; y += cell) {
      for (let x = 0; x + cell <= W; x += cell) {
        all++;
        if (v && Math.hypot((x + cell / 2) / dpr - v.x, (y + cell / 2) / dpr - v.y) < v.r * 2.1) continue;
        let lo = 255;
        let hi = 0;
        for (let j = 2; j < cell; j += 4) {
          for (let i = 2; i < cell; i += 4) {
            const q = ((y + j) * W + x + i) * 4;
            const l = px[q] * 0.3 + px[q + 1] * 0.59 + px[q + 2] * 0.11;
            if (l < lo) lo = l;
            if (l > hi) hi = l;
          }
        }
        if (hi - lo > 14) on++;
      }
    }
    return on / all;
  }

  const GW = 64;
  const GH = 48;
  let film = [];
  window.lab = {
    async shot(b64, lines, dpr, v) {
      const bmp = await bitmap(b64);
      const ctx = board(bmp.width, bmp.height);
      ctx.drawImage(bmp, 0, 0);
      const { data } = ctx.getImageData(0, 0, bmp.width, bmp.height);
      return { contrast: lines.map((l) => (l ? contrast(data, bmp.width, bmp.height, l, dpr) : null)), used: used(data, bmp.width, bmp.height, dpr, v) };
    },
    async cast(frames) {
      for (const f of frames) {
        const ctx = board(GW, GH);
        ctx.imageSmoothingQuality = 'medium';
        ctx.drawImage(await bitmap(f.b64), 0, 0, GW, GH);
        const d = ctx.getImageData(0, 0, GW, GH).data;
        film.push({ t: f.t, L: Float32Array.from({ length: GW * GH }, (_, i) => (d[i * 4] * 0.3 + d[i * 4 + 1] * 0.59 + d[i * 4 + 2] * 0.11) / 255) });
      }
    },
    /** Cuts, things that pop up in a single frame, and flashes. `holes` are places with a film of their own. */
    flow(W, H, holes) {
      const cells = [];
      for (let i = 0; i < GW * GH; i++) {
        const x = ((i % GW) + 0.5) * (W / GW);
        const y = (Math.floor(i / GW) + 0.5) * (H / GH);
        if (!holes.some(([a, b, w, h]) => x > a - 8 && x < a + w + 8 && y > b - 8 && y < b + h + 8)) cells.push(i);
      }
      const f = film.sort((a, b) => a.t - b.t); // decoded in parallel
      film = [];
      const all = GW * GH;
      const box = (on) => {
        const xs = on.map((i) => i % GW);
        const ys = on.map((i) => Math.floor(i / GW));
        const [a, b] = [Math.min(...xs), Math.min(...ys)];
        return [a, b, Math.max(...xs) + 1 - a, Math.max(...ys) + 1 - b].map((v, i) => Math.round(v * (i % 2 ? H / GH : W / GW)));
      };
      const area = f.map((q, i) => (i ? cells.reduce((n, c) => n + (Math.abs(q.L[c] - f[i - 1].L[c]) > 0.07), 0) / all : 0));
      const change = f.map((q, i) => (i ? cells.reduce((n, c) => n + Math.abs(q.L[c] - f[i - 1].L[c]), 0) / all : 0));
      const events = [];
      for (let i = 1; i < f.length; i++) {
        if (area[i] < 0.05) continue;
        let around = 0; // a dissolve spreads its change over many frames, a cut has it all in one
        for (let k = i; k > 0 && f[i].t - f[k].t < 250; k--) around += change[k];
        for (let k = i + 1; k < f.length && f[k].t - f[i].t < 250; k++) around += change[k];
        if (change[i] > around * (area[i] >= 0.3 ? 0.55 : 0.7)) events.push({ kind: area[i] >= 0.3 ? 'cut' : 'pop', t: f[i].t, share: area[i], gap: f[i].t - f[i - 1].t,
          at: box(cells.filter((c) => Math.abs(f[i].L[c] - f[i - 1].L[c]) > 0.07)) });
      }
      const near = (i, ms) => { // the frame that was on screen ms before (or after) frame i
        let k = i;
        while (f[k + Math.sign(ms)] && Math.abs(f[k + Math.sign(ms)].t - f[i].t) <= Math.abs(ms)) k += Math.sign(ms);
        return k;
      };
      for (let i = 1; i < f.length - 1; i++) {
        let best = 0;
        let spot = null;
        for (const [a, b] of [[-90, 90], [-90, 260], [-260, 90], [-260, 260]]) {
          const [p, q] = [f[near(i, a)], f[near(i, b)]];
          for (const s of [1, -1]) {
            const on = cells.filter((c) => (f[i].L[c] - p.L[c]) * s > 0.14 && (f[i].L[c] - q.L[c]) * s > 0.14);
            if (on.length / all > best) [best, spot] = [on.length / all, on];
          }
        }
        if (best > 0.12) events.push({ kind: 'flash', t: f[i].t, share: best, at: box(spot) });
      }
      return { events, frames: f.length };
    },
    /** One row, time from left to right. */
    async sheet(shots, title) {
      const bmps = await Promise.all(shots.map((s) => bitmap(s.b64)));
      const w = bmps[0].width > bmps[0].height ? 400 : 250;
      const h = Math.round((w * bmps[0].height) / bmps[0].width);
      const ctx = board(shots.length * (w + 8) + 8, h + 58);
      ctx.fillStyle = '#17181c';
      ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
      ctx.fillStyle = '#fff';
      ctx.font = '600 19px "Noto Sans KR", "Noto Sans CJK KR", sans-serif';
      ctx.fillText(title, 10, 25);
      ctx.font = '14px sans-serif';
      ctx.imageSmoothingQuality = 'high';
      bmps.forEach((b, i) => {
        ctx.drawImage(b, 8 + i * (w + 8), 52, w, h);
        ctx.fillText(shots[i].label, 10 + i * (w + 8), 46);
      });
      return encode(ctx);
    },
    async crops(items, dpr) {
      const w = 420;
      const h = 250;
      const cols = Math.min(4, items.length);
      const ctx = board(cols * (w + 8) + 8, Math.ceil(items.length / cols) * (h + 34) + 8);
      ctx.fillStyle = '#17181c';
      ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
      ctx.font = '15px "Noto Sans KR", "Noto Sans CJK KR", sans-serif';
      ctx.imageSmoothingQuality = 'high';
      for (const [i, it] of items.entries()) {
        const bmp = await bitmap(it.b64);
        const [x, y, bw, bh] = it.at;
        const k = Math.min(2 * dpr, w / (bw * 1.3 + 40), h / (bh * 1.5 + 40), Math.max(w / (bmp.width / dpr), h / (bmp.height / dpr)) * 6);
        const ox = 8 + (i % cols) * (w + 8);
        const oy = 30 + Math.floor(i / cols) * (h + 34);
        const [cx, cy] = [x + bw / 2, y + bh / 2];
        ctx.save();
        ctx.beginPath();
        ctx.rect(ox, oy, w, h);
        ctx.clip();
        ctx.fillStyle = '#3a3b42';
        ctx.fillRect(ox, oy, w, h);
        ctx.translate(ox + w / 2, oy + h / 2);
        ctx.scale(k, k);
        ctx.drawImage(bmp, -cx, -cy, bmp.width / dpr, bmp.height / dpr);
        ctx.strokeStyle = '#ff2d55';
        ctx.lineWidth = 2 / k;
        ctx.strokeRect(x - cx - 3 / k, y - cy - 3 / k, bw + 6 / k, bh + 6 / k);
        ctx.restore();
        ctx.fillStyle = '#fff';
        ctx.fillText(it.label.slice(0, 52), ox, oy - 8);
      }
      return encode(ctx);
    },
  };
}

// ------------------------------------------------------------------ watching one request

async function openStage(browser, view, query, alone = false) {
  const page = await browser.newPage({ viewport: VIEWS[view], deviceScaleFactor: DPR });
  const link = { sink: null, errors: [] };
  page.on('websocket', (ws) => ws.on('framereceived', ({ payload }) => link.sink?.(JSON.parse(String(payload)))));
  if (alone) await page.routeWebSocket(/\/ws/, () => {}); // nothing but what is played reaches this page
  page.on('pageerror', (e) => link.errors.push(String(e).slice(0, 200)));
  page.on('console', (m) => m.type() === 'warning' && /^cue failed/.test(m.text()) && link.errors.push(m.text().slice(0, 200)));
  page.on('response', (r) => r.status() >= 400 && /\/(media|fonts|songs)\//.test(r.url()) && link.errors.push(`${r.status()} ${new URL(r.url()).pathname}`));
  await page.addInitScript(eyes);
  await page.goto(`${BASE}/${query}`);
  await page.waitForFunction(() => window.__stage && window.__eyes);
  await sleep(1500);
  return { page, link, cdp: await page.context().newCDPSession(page) };
}

const stripped = (xml) => xml.replace(/<style[\s\S]*?<\/style>/gi, ' ').replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim();
const attr = (xml, name) => new RegExp(`^<cue\\b[^>]*?\\s${name}="([^"]*)"`, 'i').exec(xml)?.[1];

async function watch({ page, link, cdp }, lab, view, act, secs, song) {
  const { width, height } = VIEWS[view];
  const messages = [];
  const samples = [];
  const work = [];
  const cast = [];
  const shoot = async () => (await cdp.send('Page.captureScreenshot', { format: 'jpeg', quality: 90 })).data;
  const onFrame = (e) => {
    cast.push({ t: e.metadata.timestamp * 1000, b64: e.data });
    cdp.send('Page.screencastFrameAck', { sessionId: e.sessionId }).catch(() => {});
    if (cast.length >= 120) work.push(lab.evaluate((f) => window.lab.cast(f), cast.splice(0)));
  };
  link.errors.length = 0;
  const before = { t: 0, b64: await shoot() };
  await page.evaluate(() => window.__eyes.mark());
  cdp.on('Page.screencastFrame', onFrame);
  await cdp.send('Page.startScreencast', { format: 'jpeg', quality: 60, maxWidth: width >> 2, maxHeight: height >> 2, everyNthFrame: 1 });
  const t0 = Date.now();
  const running = new Map();
  let lastMessage = t0;
  let singing = null;
  let done = null;
  link.sink = (m) => {
    if ((m.stream ?? m.id) === 'rest' && m.type !== 'data') return; // the world she rests in is not part of the answer
    messages.push({ dt: (Date.now() - t0) / 1000, ...m });
    if (m.type === 'stream') running.set(m.id, m.state === 'start');
    if (m.type === 'data' && m.key === 'music') singing ??= { id: m.value.id, t: Date.now() };
    if (m.type !== 'signal') lastMessage = Date.now();
  };
  await act(link.sink);
  const player = song && setInterval(() => { // the app's part: it plays the music and tells the page where it is
    if (singing) page.evaluate((m) => window.velody?.receive(m), { type: 'music', id: singing.id, position: Date.now() - singing.t, playing: true }).catch(() => {});
  }, 250);
  for (let n = 1; ; n++) {
    await sleep(Math.max(0, t0 + n * PACE - Date.now()));
    const look = await page.evaluate(() => window.__eyes.look());
    const b64 = await shoot();
    const after = await page.evaluate(() => window.__eyes.still());
    const flat = look.texts.flatMap((b) => b.lines);
    const s = { ...look, t: look.t - t0, b64 };
    samples.push(s);
    flat.forEach((l, i) => (l.moving = Math.hypot(l.from[0] - after[i][0], l.from[1] - after[i][1]) > 1.5));
    work.push(lab.evaluate(([shot, lines, dpr, v]) => window.lab.shot(shot, lines, dpr, v), [b64, flat, DPR, look.velody]).then((r) => {
      s.used = r.used;
      flat.forEach((l, i) => Object.assign(l, r.contrast[i] ?? {}));
    }));
    const t = Date.now();
    const idle = running.size && ![...running.values()].includes(true) && t - lastMessage > 1200;
    if (idle) done ??= lastMessage - t0;
    else done = null;
    const over = song ? singing && t - singing.t > SINGING : done != null && t - t0 > done + SETTLE;
    if (over || t - t0 > secs * 1000) break;
  }
  clearInterval(player);
  link.sink = null;
  const end = Date.now();
  await cdp.send('Page.stopScreencast');
  cdp.off('Page.screencastFrame', onFrame);
  const [seenAt, beat, lost, stuck] = await page.evaluate((since) => [window.__eyes.seenAt(), window.__eyes.frames(since), window.__eyes.lostStyles(),
    window.__stage.queue.map((q) => ({ id: q.el.id, at: q.at, s: q.el.textContent.replace(/\s+/g, ' ').trim() }))], t0);
  work.push(lab.evaluate((f) => window.lab.cast(f), cast));
  await Promise.all(work);
  const holes = samples.flatMap((s) => s.players);
  const flow = await lab.evaluate(([w, h, q]) => window.lab.flow(w, h, q), [width, height, holes]);
  for (const e of flow.events) e.t -= t0;
  return { view, messages, samples, before, seconds: (end - t0) / 1000, seen: seenAt && (seenAt - t0) / 1000, done: done && done / 1000, flow, beat, lost, stuck,
    t0, errors: [...new Set(link.errors)] };
}

// ------------------------------------------------------------------ from observations to findings

const plain = (s) => s.toLowerCase().replace(/[\s"'“”‘’.,!?·…:;()\-–—~]/g, '');
const inside = (a, b) => {
  const w = Math.min(a.x + a.w, b.x + b.w) - Math.max(a.x, b.x);
  const h = Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y);
  return w > 0 && h > 0 ? { w, h, share: (w * h) / Math.min(a.w * a.h, b.w * b.h) } : null;
};
const INTERNAL = [
  /\b[\w-]+\.(?:py|mjs|js|ts|kt|md|jsonl?|html|css|png|jpe?g|webp|webm|glb|svg|mp3|m4a|wav|sh|ya?ml|toml)\b/i,
  /\b(?=[a-f]*\d)(?=\d*[a-f])[0-9a-f]{7,40}\b/i,
  /(?:^|\s)#\d{2,}\b/, /\bPR\s?#?\d+/, /\b[a-z]+_[a-z0-9_]+\b/i, /\b[a-z]{3,}[A-Z][a-zA-Z]+\b/, /\b[a-z][a-z0-9]*(?:-[a-z0-9]+){2,}\b/,
  /\b(?:yt|pic|3d)-[\w-]{6,}/, /\b(?:undefined|null|NaN|WMO|JSON|HTTP|not found|loading|lorem)\b/i,
  /\b(?:claude|opus|sonnet|gpt|bunker|omp|rex|tmux|ffmpeg|comfyui|open-?meteo)\b/i,
];
const LABELS = /\b(?:today|now|live|weather|score|updated|source|result|rain|wind|temp|humidity|sunset|sunrise|high|low|total|question|answer|step|status|info|data|chart)\b/i;

/** Remembers in which samples something was wrong, and calls it a finding when it stayed long enough to be noticed. */
class Tracks {
  constructor() {
    this.map = new Map();
  }
  add(key, i, value, detail) {
    const k = this.map.get(key) ?? this.map.set(key, { hits: [] }).get(key);
    k.hits.push({ i, value, ...detail });
  }
  /** `least` samples in a row, or present in the finished picture. */
  *lasting(least, lastSample) {
    for (const { hits } of this.map.values()) {
      let run = [hits[0]];
      let best = run;
      for (const h of hits.slice(1)) {
        if (h.i === run[run.length - 1].i) continue;
        run = h.i - run[run.length - 1].i <= 1 ? [...run, h] : [h];
        if (run.length > best.length) best = run;
      }
      const stays = hits.some((h) => h.i === lastSample) && hits.some((h) => h.i === lastSample - 1);
      if (best.length >= least || stays) yield { run: stays && run.length >= 2 ? run : best, stays };
    }
  }
}

function findingsOf(r, ask, song) {
  const { width: W, height: H } = VIEWS[r.view];
  const out = [];
  const S = r.samples;
  const lastSample = S.length - 1;
  const say = (kind, sev, t, what, more = {}) => out.push({ kind, sev, t: Math.round(t / 100) / 10, what: String(what).slice(0, 90), ...more });
  const cues = r.messages.filter((m) => m.type === 'cue');
  const fresh = plain(cues.map((m) => stripped(m.xml)).join(' '));
  const freshIds = new Set(cues.map((m) => attr(m.xml, 'id')));
  const said = plain(ask);
  const settled = (i) => S[i].t > (r.done ?? Infinity) * 1000 + 1800;
  const box = (l) => [l.x, l.y, l.w, l.h].map(Math.round);
  const secs = (run) => Math.round((S[run[run.length - 1].i].t - S[run[0].i].t) / 100) / 10 + PACE / 1000;
  const track = Object.fromEntries(['overlap', 'offscreen', 'clipped', 'covered', 'contrast', 'small', 'duplicate', 'leftover', 'lingers', 'velody', 'empty', 'internal', 'english']
    .map((k) => [k, new Tracks()]));

  S.forEach((s, i) => {
    const lines = s.texts.flatMap((b) => b.lines.map((l) => ({ ...l, b })));
    const legible = lines.filter((l) => l.alpha >= LIMITS.decoration && !(l.size > 120 && l.alpha < 0.5));
    for (const l of lines) {
      if (l.b.zone === 'chrome' || l.alpha < 0.2) continue;
      const key = `${l.b.cue}|${plain(l.s)}`;
      if (!l.moving && !l.over && l.low != null && !l.b.old && l.painted > 0.25) {
        const need = l.size >= LIMITS.largeText || (l.bold && l.size >= 18.6) ? 3 : 4.5;
        if (l.low < need * 0.9) track.contrast.add(key, i, l.low, { l, need });
      }
    }
    for (const l of legible) {
      const key = `${l.b.cue}|${plain(l.s)}`;
      if (l.b.zone === 'chrome') continue;
      const slack = Math.max(2, l.size * 0.04);
      const lost = Math.max(-l.x, -l.y, l.x + l.w - W, l.y + l.h - H);
      if (lost > slack) track.offscreen.add(key, i, lost, { l });
      else if (l.cut && l.size >= 8) track.clipped.add(key, i, l.cut, { l });
      if (l.over && !l.b.old && (l.painted == null || l.painted < 0.55 || !l.color)) track.covered.add(key, i, 1, { l, over: l.over });
      if (l.size < LIMITS.smallText && !l.b.old) track.small.add(key, i, l.size, { l });
      const shown = l.b.s;
      const code = INTERNAL.map((q) => q.exec(shown)?.[0]).find((q) => q && !said.includes(plain(q)));
      if (code) track.internal.add(plain(code), i, 0, { l, code: code.trim() });
      else if (!/[가-힣]/.test(shown) && LABELS.test(shown)) track.english.add(plain(shown), i, 0, { l });
      if (l.b.old && !fresh.includes(plain(l.b.s))) {
        if (settled(i)) track.leftover.add(key, i, 0, { l });
        else if (r.seen && s.t > r.seen * 1000 + 6000) track.lingers.add('text', i, 0, { l });
      }
    }
    for (let a = 0; a < legible.length; a++) {
      for (let b = a + 1; b < legible.length; b++) {
        const [p, q] = [legible[a], legible[b]];
        if (p.b === q.b && p.b.zone !== 'stage') continue;
        if (p.over || q.over || (p.b.old && q.b.old)) continue; // hidden words are reported as covered
        const both = inside(p.shown, q.shown);
        if (!both || both.share < 0.12 || both.h < Math.min(p.h, q.h) * 0.2 || both.w < 4) continue;
        if (plain(p.s) === plain(q.s) && both.share > 0.6) continue; // an echo of itself is an effect
        track.overlap.add([`${p.b.cue}|${plain(p.s)}`, `${q.b.cue}|${plain(q.s)}`].sort().join('×'), i, both.share, { l: p, other: q });
      }
    }
    for (const x of s.art) {
      if (freshIds.has(x.cue.split('/').pop())) continue;
      const l = { s: 'picture of the previous answer', x: x.at[0], y: x.at[1], w: x.at[2], h: x.at[3], b: { cue: x.cue } };
      if (settled(i)) track.leftover.add(x.cue, i, 0, { l });
      else if (r.seen && s.t > r.seen * 1000 + 6000) track.lingers.add('art', i, 0, { l });
    }
    if (settled(i)) {
      const blocks = s.texts.filter((b) => b.zone === 'stage' && b.lines.some((l) => l.alpha >= LIMITS.decoration) && plain(b.s).length >= 2);
      for (let a = 0; a < blocks.length; a++) {
        for (let b = a + 1; b < blocks.length; b++) {
          const [p, q] = [blocks[a], blocks[b]];
          if (p.cue === q.cue) continue;
          const [x, y] = [plain(p.s), plain(q.s)].sort((m, n) => m.length - n.length);
          if (x === y || (x.length >= 6 && y.includes(x))) {
            const both = inside(p.lines[0], q.lines[0]);
            if (!both || both.share < 0.6) track.duplicate.add([x, p.cue, q.cue].sort().join('|'), i, 0, { l: { ...p.lines[0], s: p.s, b: p }, other: { ...q.lines[0], b: q } });
          }
        }
      }
    }
    if (s.velody) {
      const v = s.velody;
      if (v.hidden >= 3 || v.r < 10) track.velody.add('v', i, v.hidden, { v });
      else {
        const face = { x: v.x - v.r * 0.55, y: v.y - v.r * 0.45, w: v.r * 1.1, h: v.r * 0.9 };
        const onFace = legible.find((l) => /text|front/.test(l.b.layer ?? '') && (inside(l, face)?.share ?? 0) > 0.25 && inside(l, face).w * inside(l, face).h > face.w * face.h * 0.12);
        if (onFace) track.velody.add('v', i, 1, { v, l: onFace });
      }
    }
    const bare = !legible.some((l) => l.b.zone === 'stage') && !s.players.length && s.used < 0.07;
    const had = i && (r.hadContent || (r.seen && s.t > r.seen * 1000));
    if (bare && had) track.empty.add('e', i, s.used, {});
  });

  const from = (run) => S[run[0].i].t;
  const worst = (run) => run.reduce((a, b) => (b.value > a.value ? b : a));
  for (const { run, stays } of track.overlap.lasting(3, lastSample)) {
    const h = worst(run);
    say('overlap', h.value > 0.3 && !h.l.b.old && !h.other.b.old ? 3 : 2, S[h.i].t, `${h.l.s} × ${h.other.s}`, { secs: secs(run), stays, share: +h.value.toFixed(2), cues: [h.l.b.cue, h.other.b.cue], at: box(h.l) });
  }
  for (const { run, stays } of track.offscreen.lasting(3, lastSample)) {
    const h = worst(run);
    say('offscreen', h.value > h.l.h * 0.3 ? 3 : 2, S[h.i].t, h.l.s, { secs: secs(run), stays, px: Math.round(h.value), cues: [h.l.b.cue], at: box(h.l) });
  }
  for (const { run, stays } of track.clipped.lasting(3, lastSample)) say('clipped', 3, from(run), run[0].l.s, { secs: secs(run), stays, cues: [run[0].l.b.cue], at: box(run[run.length >> 1].l) });
  for (const { run, stays } of track.covered.lasting(3, lastSample)) say('covered', 3, from(run), `${run[0].l.s} (under ${run[0].over.what})`, { secs: secs(run), stays, cues: [run[0].l.b.cue, run[0].over.cue], at: box(run[0].l) });
  for (const { hits } of track.contrast.map.values()) {
    const key = `${hits[0].l.b.cue}|${plain(hits[0].l.s)}`;
    const seen = S.filter((s) => s.texts.some((b) => b.cue === hits[0].l.b.cue && b.lines.some((l) => `${b.cue}|${plain(l.s)}` === key && l.painted > 0.25))).length;
    const bad = new Set(hits.map((h) => h.i)).size;
    if (bad < 2 || bad < seen * 0.2) continue;
    const h = hits.reduce((a, b) => (b.value < a.value ? b : a));
    say('contrast', h.value < 2 ? 3 : h.value < h.need * 0.7 ? 2 : 1, S[h.i].t, h.l.s, { ratio: +h.value.toFixed(1), need: h.need, share: +(bad / seen).toFixed(2), px: Math.round(h.l.size), cues: [h.l.b.cue], at: box(h.l) });
  }
  for (const { run, stays } of track.small.lasting(4, lastSample)) {
    const l = run[0].l;
    const credit = /출처|위키|유튜브|youtube|wikipedia|©|사진|기준/i.test(l.s);
    say('small', credit ? 1 : l.size < 10 ? 3 : 2, from(run), l.s, { px: +l.size.toFixed(1), secs: secs(run), stays, credit, cues: [l.b.cue], at: box(l) });
  }
  for (const { run } of track.duplicate.lasting(2, lastSample)) say('duplicate', 1, from(run), run[0].l.s, { cues: [run[0].l.b.cue, run[0].other.b.cue], at: box(run[0].other) });
  for (const { run } of track.leftover.lasting(2, lastSample)) say('leftover', 3, from(run), run[0].l.s, { cues: [run[0].l.b.cue], at: box(run[0].l) });
  for (const { run } of track.lingers.lasting(4, -1)) say('lingers', 1, from(run), run[0].l.s, { secs: secs(run), cues: [run[0].l.b.cue], at: box(run[0].l) });
  for (const { run, stays } of track.internal.lasting(2, lastSample)) say('internal', 2, from(run), run[0].code, { stays, cues: [run[0].l.b.cue], at: box(run[0].l) });
  for (const { run, stays } of track.english.lasting(3, lastSample)) say('english', 1, from(run), run[0].l.b.s, { stays, cues: [run[0].l.b.cue], at: box(run[0].l) });
  for (const { run, stays } of track.velody.lasting(3, lastSample)) {
    const { v, l } = run[0];
    say('velody', 2, from(run), l ? `words on her face: ${l.s}` : v.r < 10 ? 'too small to see' : `behind ${v.by?.what}`, { secs: secs(run), stays, cues: [l?.b.cue ?? v.by?.cue], at: [v.x - v.r, v.y - v.r, v.r * 2, v.r * 2].map(Math.round) });
  }
  for (const { run } of track.empty.lasting(2, lastSample)) say('empty', secs(run) > 2 ? 3 : 2, from(run), `nothing on screen for ${secs(run)} s`, { secs: secs(run), at: [0, 0, W, H] });

  if (!song) for (const q of r.stuck) say('waiting', 3, S[lastSample].t, `${q.id} never came, it waits for ${q.at}: ${q.s}`, { cues: [q.id] });
  for (const q of r.lost) say('unstyled', q.dead >= q.all * 0.4 ? 3 : 1, S[lastSample].t, `${q.dead} of ${q.all} style rules reach nothing, like ${q.example}`, { cues: [q.cue], at: q.at });

  // movement
  const singing = r.messages.some((m) => m.type === 'data' && m.key === 'music');
  const merged = [];
  for (const e of r.flow.events) {
    const near = merged.find((m) => m.kind === e.kind && e.t - m.until < 400);
    if (near) Object.assign(near, { until: e.t, share: Math.max(near.share, e.share), n: near.n + 1 });
    else merged.push({ ...e, until: e.t, n: 1 });
  }
  const flashes = merged.filter((e) => e.kind === 'flash');
  const tooMany = flashes.filter((e, i) => flashes[i + 2] && flashes[i + 2].t - e.t < 1000);
  for (const e of singing ? tooMany.slice(0, 1) : flashes) say('flash', e.share > 0.3 ? 3 : 2, e.t, `${Math.round(e.share * 100)}% of the screen flashes${singing ? ` (${flashes.length} times)` : ''}`, { share: +e.share.toFixed(2), at: e.at });
  const gaps = r.beat.ticks.slice(1).map((t, i) => ({ t: t - r.t0, ms: t - r.beat.ticks[i] }));
  const fps = r.beat.ticks.length / r.seconds;
  const long = gaps.filter((g) => g.ms > LIMITS.longFrame).sort((a, b) => b.ms - a.ms);
  for (const e of merged.filter((q) => q.kind !== 'flash' && !flashes.some((f) => Math.abs(f.t - q.t) < 350))) {
    const stalled = e.gap > 50 || long.some((g) => Math.abs(g.t - e.t) < 350);
    if (e.share < 0.06 || (e.kind === 'pop' && stalled)) continue; // movement skipped by a stall is reported as the stall
    say(e.kind, e.kind === 'cut' && !stalled ? 3 : e.share > 0.12 ? 2 : 1, e.t, `${Math.round(e.share * 100)}% of the screen changes in one frame${stalled ? ' around a stall' : ''}`, { share: +e.share.toFixed(2), at: e.at });
  }
  if (fps < LIMITS.fps) say('slow', 3, 0, `${Math.round(fps)} frames per second`, { fps: Math.round(fps) });
  if (long.length) {
    const why = r.beat.slow.filter((x) => Math.abs(x.t - r.t0 - long[0].t) < 400).sort((a, b) => b.ms - a.ms)[0];
    say('stall', long[0].ms > 250 ? 2 : 1, long[0].t, `${long.length} stalls, the longest ${Math.round(long[0].ms)} ms${why ? ` (script ${why.script}, layout ${why.layout})` : ''}`, { ms: Math.round(long[0].ms), n: long.length });
  }

  // is it all there
  if (song && !singing) say('nosong', 3, r.seconds * 1000, `no song after ${Math.round(r.seconds)} s`);
  const textSeen = r.seen != null;
  if (!textSeen) say('nothing', 3, r.seconds * 1000, 'the answer never appeared', { at: [0, 0, W, H] });
  else if (r.seen > LIMITS.firstSeen) say('late', r.seen > 12 ? 3 : 2, r.seen * 1000, `first sight of the answer after ${r.seen.toFixed(1)} s`, { secs: +r.seen.toFixed(1) });
  if (r.done == null && !singing) say('unfinished', 2, r.seconds * 1000, `still being drawn after ${Math.round(r.seconds)} s`);
  else if (r.done > LIMITS.complete && !singing) say('long', 1, r.done * 1000, `complete after ${Math.round(r.done)} s`);
  const end = S[lastSample];
  const wanted = new Map(cues.flatMap((m) => [...m.xml.matchAll(/data-material="([^"]+)"/g)].map((q) => [q[1], attr(m.xml, 'id')])));
  const latest = new Map(cues.filter((m) => !/^(next|hand)$/.test(attr(m.xml, 'op') ?? '')).map((m) => [attr(m.xml, 'id'), m.xml]));
  if (r.done != null && !singing) for (const [key, id] of wanted) {
    if (!latest.get(id)?.includes(key)) continue; // replaced by a later version of the same cue
    const m = end.media.find((q) => q.key === key);
    if (!m) say('missing', 3, end.t, `${key.startsWith('yt-') ? 'video' : key.endsWith('.glb') ? '3D thing' : 'picture'} ordered but not on screen`, { key, cues: [id] });
    else if (!m.loaded) say('missing', 3, end.t, 'picture place is empty', { key, cues: [id], at: m.at });
  }
  if (end.media.some((m) => m.key.startsWith('yt-') && m.a > 0.5) && end.video !== 1) say('video', 2, end.t, `the video is not playing (state ${end.video})`);
  const strip = end.media.find((m) => m.layer === 'back' && !m.old && m.loaded && m.a > 0.3 && (m.at[3] > H * 0.8 ? m.at[2] < W * 0.85 : m.at[2] > W * 0.8 && m.at[3] < H * 0.85));
  if (strip) say('strip', 3, end.t, `the background picture covers only ${Math.round((strip.at[2] * strip.at[3] * 100) / (W * H))}% of the screen`, { key: strip.key, cues: [strip.cue], at: strip.at });
  const finals = S.filter((_, i) => settled(i)).map((s) => s.used).sort((a, b) => a - b);
  const usedShare = finals.length ? finals[finals.length >> 1] : end.used;
  if (textSeen && usedShare < LIMITS.usedShare) say('sparse', 1, end.t, `only ${Math.round(usedShare * 100)}% of the screen is used`, { share: +usedShare.toFixed(2) });
  // films are made by the server that drew the recording; another one does not know them
  for (const e of r.errors) if (!args.replay || !/\.webm$/.test(e)) say('error', 2, 0, e);
  out.sort((a, b) => b.sev - a.sev || a.t - b.t);
  const groups = new Map(); // one fault of one cue is one finding, however many lines of text it hits
  for (const f of out) {
    const key = f.cues ? `${f.kind}|${f.cues[0]}` : f;
    const g = groups.get(key);
    if (g) g.also = [...(g.also ?? []), f.what];
    else groups.set(key, f);
  }
  const findings = [...groups.values()];
  const cost = { 3: 12, 2: 5, 1: 1.5 };
  return { findings, fps: Math.round(fps), used: +usedShare.toFixed(2), stalls: long.length, score: Math.max(0, Math.round(100 - findings.reduce((a, f) => a + cost[f.sev], 0))) };
}

// ------------------------------------------------------------------ keeping what was seen

async function keep(lab, name, title, r, verdict) {
  const S = r.samples;
  const nearest = (t) => S.reduce((a, b) => (Math.abs(b.t - t) < Math.abs(a.t - t) ? b : a));
  const start = Math.min((r.seen ?? 1) * 1000 + 300, S[S.length - 1].t);
  const end = S[S.length - 1].t;
  const picks = [...new Set(Array.from({ length: 7 }, (_, i) => nearest(start + ((end - start) * i) / 6)))];
  const shots = [{ b64: r.before.b64, label: 'before' }, ...picks.map((s) => ({ b64: s.b64, label: `${(s.t / 1000).toFixed(1)} s` }))];
  const write = (suffix, b64) => fs.writeFileSync(`${OUT}/${name}${suffix}.jpg`, Buffer.from(b64, 'base64'));
  write('', await lab.evaluate(([s, t]) => window.lab.sheet(s, t), [shots, title]));
  write('-final', S[S.length - 1].b64);
  const visible = verdict.findings.filter((f) => f.at).slice(0, 12).map((f) => ({ at: f.at, b64: nearest(f.t * 1000).b64, label: `${f.kind} ${f.t}s ${f.what}` }));
  if (visible.length) write('-findings', await lab.evaluate(([c, d]) => window.lab.crops(c, d), [visible, DPR]));
  fs.writeFileSync(`${OUT}/${name}.jsonl`, r.messages.map((m) => JSON.stringify(m)).join('\n') + '\n');
}

const browserOf = () => chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome', headless: true,
  args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization', `--force-device-scale-factor=${DPR}`, '--autoplay-policy=no-user-gesture-required', '--mute-audio'] });

async function withLab(run) {
  const [browser, dark] = await Promise.all([browserOf(), browserOf()]);
  const lab = await dark.newPage();
  await lab.evaluate(darkroom);
  try {
    return await run(browser, lab);
  } finally {
    await Promise.all([browser.close(), dark.close()]);
  }
}

async function examine(stage, lab, { name, view, title, ask, act, secs, song = false, extra = {} }) {
  const hadContent = await stage.page.evaluate(() => document.querySelectorAll('.cue').length > 0);
  const r = Object.assign(await watch(stage, lab, view, act, secs, song), { hadContent });
  const verdict = findingsOf(r, ask, song);
  await keep(lab, name, title, r, verdict);
  const { findings, ...numbers } = verdict;
  const row = { name, view, ask, ...extra, first: r.seen && +r.seen.toFixed(1), done: r.done && +r.done.toFixed(1), ...numbers, load: Math.round(os.loadavg()[0]), cues: r.messages.filter((m) => m.type === 'cue').length, findings };
  console.log(`${name.padEnd(26)} ${String(row.first ?? '-').padStart(5)}s ${String(row.done ?? '-').padStart(5)}s ${String(row.fps).padStart(3)} fps ${String(Math.round(row.used * 100)).padStart(3)}%  ${String(row.score).padStart(3)}  ${tally(findings)}`);
  return row;
}
const tally = (findings) => Object.entries(findings.reduce((a, f) => ((a[f.kind] = (a[f.kind] ?? 0) + 1), a), {})).map(([k, n]) => (n > 1 ? `${k}×${n}` : k)).join(' ') || 'clean';

// ------------------------------------------------------------------ asking

/** The gateway's own door when the server has one, otherwise the page's ask box. */
async function control() {
  const local = /127\.0\.0\.1|localhost/.test(BASE);
  const token = local ? '' : `?token=${fs.readFileSync(`${os.homedir()}/.config/velody/gateway.token`, 'utf8').trim()}`;
  const ws = new WebSocket(`${BASE.replace(/^http/, 'ws')}/control${token}`);
  return new Promise((r) => {
    ws.onopen = () => r(ws);
    ws.onerror = () => r(null);
  });
}

async function questions() {
  const { sequences } = JSON.parse(fs.readFileSync(`${HERE}/questions.json`, 'utf8'));
  const only = typeof args.only === 'string' ? args.only.split(',') : null;
  const views = String(args.vp || 'land,port').split(',');
  const both = views.flatMap((view) => sequences.map((q, i) => ({ view, turn: i % 2, id: q.id, asks: q.asks.filter((a) => !only || only.includes(q.id) || only.includes(`${q.id}/${a.id}`)) })))
    .filter((j) => j.asks.length);
  const jobs = args.once ? both.filter((j) => views.indexOf(j.view) === j.turn % views.length) : both; // every request on one of the screens
  const door = await control();
  const rows = [];
  let serial = 0;
  const worker = (jobs) => withLab(async (browser, lab) => {
    for (let job = jobs.shift(); job; job = jobs.shift()) {
      const device = `audit-${process.pid}-${++serial}`;
      const query = new URLSearchParams({ device, ...(door ? { app: 1 } : {}) });
      const stage = await openStage(browser, job.view, `?${query}`);
      for (const a of job.asks) {
        const words = [a.say].flat();
        const act = door
          ? () => words.forEach((ask, i) => door.send(JSON.stringify({ type: 'show', id: `${device}-${a.id}-${i}`, device, ask, data: null, look_up: true, choices: [], optional: false, location: null, ...(args.model ? { model: args.model } : {}) })))
          : () => stage.page.evaluate((q) => window.__stage.open(q), { ask: words.join(' '), ...(args.model ? { model: args.model } : {}) });
        try {
          rows.push(await examine(stage, lab, { name: `${job.id}-${a.id}-${job.view}`, view: job.view, title: `${words.join(' ')}   (${job.view})`, ask: words.join(' '), act,
            secs: a.secs ?? Number(args.secs || 60), song: a.kind === 'song', extra: { sequence: job.id, kind: a.kind } }));
        } catch (e) {
          console.error(`${job.id}/${a.id} ${job.view}: ${e.stack}`);
          break;
        }
        report(rows);
      }
      await stage.page.close();
    }
  });
  const songs = jobs.filter((j) => j.asks.some((a) => a.kind === 'song'));
  const others = jobs.filter((j) => !songs.includes(j));
  if (others.length) await Promise.all(Array.from({ length: Math.min(others.length, Number(args.jobs || 2)) }, () => worker(others)));
  if (songs.length) await worker(songs); // alone: one song keeps every hand of the model busy
  door?.close();
  return rows;
}

/** Plays messages in their own time through the page's public entrance. */
const perform = (stage, messages) => (sink) => {
  const t0 = Date.now();
  return void (async () => {
    for (const { dt = 0, ...m } of messages) {
      await sleep(t0 + dt * 1000 - Date.now() > 0 ? t0 + dt * 1000 - Date.now() : 0);
      sink(m);
      await stage.page.evaluate((q) => window.__stage.handle(q), m);
    }
  })().catch(() => {}); // the page was closed before the recording ended
};

async function replays() {
  const files = String(args.replay).split(',');
  return withLab(async (browser, lab) => {
    const rows = [];
    for (const view of String(args.vp || 'land,port').split(',')) {
      const stage = await openStage(browser, view, '', true);
      for (const file of files) {
        const messages = fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
        const ask = messages.find((m) => m.type === 'say')?.text ?? path.basename(file);
        rows.push(await examine(stage, lab, { name: `${path.basename(file, '.jsonl')}-${view}`, view, title: `${ask}   (${view})`, ask, act: perform(stage, [{ type: 'moment' }, ...messages]),
          secs: Number(args.secs || 60) }));
      }
      await stage.page.close();
    }
    return rows;
  });
}

// ------------------------------------------------------------------ proof

const cue = (id, attrs, body, dt = 0) => ({ dt, type: 'cue', stream: 's', seq: 0, xml: `<cue id="${id}" ${attrs}>${body}</cue>` });
const stream = (state, dt = 0) => ({ dt, type: 'stream', id: 's', state });
const SCENE = cue('scene', 'op="scene" palette="#ffd9a0 #ff9d6c #7fb4ff #22304f #ffffff" ink="#fff6e8" bg="linear-gradient(180deg,#101a33,#2b2350 60%,#4a2a4c)" camera="0"', '');
const LEAD = cue('lead', 'layer="text" place="0.04 0.04 0.56 0.36" align="start start"', '<style>h1{font:800 1em Noto Sans KR;margin:0;line-height:1.1}p{font:500 .3em Noto Sans KR;margin:.3em 0 0}</style><h1>이틀 남았어요</h1><p>이번 주 금요일이 성탄절이에요</p>');
const HILLS = cue('hills', 'layer="back" place="full"', '<svg viewBox="0 0 100 100" preserveAspectRatio="none"><path d="M0 70 Q25 52 50 68 T100 62 V100 H0Z" fill="#3b2f5e"/><path d="M0 82 Q30 68 60 82 T100 78 V100 H0Z" fill="#2a2347"/><circle cx="80" cy="24" r="6" fill="#ffe3b0"/><path d="M8 60l3-9 3 9zM18 62l4-12 4 12zM30 60l3-9 3 9z" fill="#5a7f78"/></svg>');
const SELF = cue('velody', 'op="velody" place="0.68 0.52 0.28 0.36" mood="happy" shape="0.3"', '');
const NOTE = cue('note', 'layer="info" place="0.04 0.72 0.5 0.16" align="start center"', '<p style="margin:0;font:600 1em Noto Sans KR">선물 준비할 시간은 아직 넉넉해요</p>');
const GOOD = [stream('start'), SCENE, LEAD, { ...HILLS, dt: 0.3 }, { ...SELF, dt: 0.4 }, { ...NOTE, dt: 0.6 }];
const late = (...m) => [...GOOD, ...m.map((x) => ({ ...x, dt: x.dt || 2.5 })), stream('end', 6)];

const DEFECTS = {
  clean: { want: [], messages: [...GOOD, stream('end', 3)] },
  'clean, after another answer': { want: [], first: [...GOOD, stream('end', 1)], messages: [{ type: 'moment' }, stream('start'), SCENE,
    cue('lead', 'layer="text" place="0.04 0.04 0.56 0.36" align="start start"', '<p style="margin:0;font:800 1em Noto Sans KR">눈은 안 와요</p>', 0.4), { ...HILLS, dt: 0.5 }, { ...SELF, dt: 0.6 }, stream('end', 3)] },
  'text on text': { want: ['overlap'], messages: late(cue('more', 'layer="info" place="0.06 0.1 0.5 0.2" align="start start"', '<p style="margin:0;font:700 1em Noto Sans KR">케이크도 골라 둘까요</p>')) },
  'text cut by its box': { want: ['clipped'], messages: late(cue('more', 'layer="info" place="0.04 0.44 0.3 0.1" align="start start"', '<div style="width:5em;overflow:hidden;white-space:nowrap;font:600 26px Noto Sans KR">가족과 함께 보내는 따뜻한 저녁</div>')) },
  'text past the edge': { want: ['offscreen'], messages: late(cue('more', 'layer="art" place="full"', '<svg viewBox="0 0 100 100"><text x="86" y="48" font-size="5" fill="#fff">트리를 꾸며 볼까요</text></svg>')) },
  'grey on grey': { want: ['contrast'], messages: late(cue('more', 'layer="info" place="0.04 0.44 0.5 0.1" align="start start"', '<p style="margin:0;font:600 24px Noto Sans KR;color:#4a4668">트리를 꾸며 볼까요</p>')) },
  'white words on a moving film': { want: ['contrast'], messages: late(cue('film', 'layer="back" place="full"',
    `<style>.sky{position:absolute;inset:0;overflow:hidden;background:#17324f}.sky i{position:absolute;inset:-10% -120%;background:repeating-linear-gradient(90deg,#17324f 0 300px,#f4f6fa 420px 700px,#17324f 820px);animation:go 7s linear infinite}@keyframes go{to{transform:translateX(820px)}}</style><div class="sky"><i></i></div>`)) },
  flash: { want: ['flash'], messages: late(cue('spark', 'layer="front" place="full" out="0.03s"', '<style>i{position:absolute;inset:-300px;background:#fff}.is-in i{animation:on .04s both}@keyframes on{from{opacity:0}}</style><i></i>', 2.5), cue('spark', 'op="remove"', '', 2.65)) },
  'a hard cut': { want: ['cut'], messages: late(cue('swap', 'layer="back" place="full"', `<style>.day{position:absolute;inset:-300px;background:#cfe6ff;opacity:0}.is-in .day{animation:on 1.2s steps(1,end) both}@keyframes on{99%{opacity:0}100%{opacity:1}}</style><div class="day"></div>`), cue('scene', 'op="scene" ink="#14203a" palette="#14203a #14203a #14203a #14203a #14203a"', '')) },
  'tiny words': { want: ['small'], messages: late(cue('more', 'layer="info" place="0.04 0.44 0.5 0.1" align="start start"', '<p style="margin:0;font:500 9px Noto Sans KR">트리와 촛불과 작은 카드까지 준비하면 좋아요</p>')) },
  'the previous answer stays': { want: ['leftover'], first: [...GOOD, stream('end', 1)], messages: [stream('start'), cue('price', 'layer="text" place="0.04 0.42 0.5 0.12" align="start start"', '<p style="margin:0;font:800 1em Noto Sans KR">천사백 원이에요</p>', 0.3), stream('end', 2)] },
  'everything disappears': { want: ['empty'], messages: late(...['lead', 'hills', 'note'].map((id) => ({ ...cue(id, 'op="remove"', ''), dt: 2.5 }))) },
  'said twice': { want: ['duplicate'], messages: late(cue('more', 'layer="info" place="0.04 0.44 0.5 0.1" align="start start"', '<p style="margin:0;font:700 1em Noto Sans KR">이틀 남았어요</p>')) },
  'internal words': { want: ['internal'], messages: late(cue('more', 'layer="info" place="0.04 0.44 0.6 0.08" align="start start"', '<p style="margin:0;font:700 1em Noto Sans KR">rain_prob 30, voice_gateway.py 기준</p>')) },
  'Velody behind a panel': { want: ['velody'], messages: late(cue('panel', 'layer="front" place="0.62 0.44 0.38 0.52"', '<svg viewBox="0 0 100 100" preserveAspectRatio="none"><rect width="100" height="100" fill="#6d5fa8"/></svg>')) },
  'words on her face': { want: ['velody'], messages: late(cue('more', 'layer="text" place="0.7 0.6 0.24 0.2"', '<p style="margin:0;font:800 1em sans-serif">메리 크리스마스</p>')) },
  'a thing that pops up': { want: ['pop'], messages: late(cue('gift', 'layer="art" place="0.1 0.42 0.4 0.24"', '<svg viewBox="0 0 100 50" preserveAspectRatio="none"><rect width="100" height="50" fill="#ffd9a0" opacity="0"><set attributeName="opacity" to="1" begin="2s"/></rect></svg>')) },
  'English labels': { want: ['english'], messages: late(cue('more', 'layer="info" place="0.04 0.44 0.5 0.06" align="start start"', '<p style="margin:0;font:700 1em sans-serif">TODAY</p>')) },
  'words under a picture': { want: ['covered'], messages: late(cue('board', 'layer="front" place="0 0.66 0.6 0.3"', '<svg viewBox="0 0 100 100" preserveAspectRatio="none"><rect width="100" height="100" fill="#6d5fa8"/></svg>')) },
  'a picture that does not exist': { want: ['missing'], messages: late(cue('photo', 'layer="info" place="0.62 0.04 0.34 0.3"', '<figure data-material="nothing-here.jpg"></figure>')) },
  'a background picture as a strip': { want: ['strip'], messages: late(cue('world', 'layer="back" place="full"', '<style>img{object-fit:cover!important}</style><div style="display:flex;justify-content:center"><figure data-material="PICTURE" style="width:40%;height:100vh"></figure></div>')) },
  'outlined words on a like colour': { want: [], messages: late(cue('more', 'layer="info" place="0.04 0.44 0.5 0.1" align="start start"', '<div style="background:#e9dcc6"><p style="margin:0;padding:.3em;font:700 24px Noto Sans KR;color:#fff6e8;text-shadow:2px 0 #1b2238,-2px 0 #1b2238,0 2px #1b2238,0 -2px #1b2238,0 0 5px #1b2238">트리를 꾸며 볼까요</p></div>')) },
  'words that wait for ever': { want: ['waiting'], messages: late(cue('more', 'layer="info" place="0.04 0.44 0.5 0.1" at="after:nobody"', '<p>트리를 꾸며 볼까요</p>')) },
  'styles that reach nothing': { want: ['unstyled'], messages: late(cue('more', 'layer="info" place="0.04 0.44 0.5 0.1" align="start start"', '<style>#nobody .a{letter-spacing:.1em}</style><p class="a" style="margin:0;font:700 1em Noto Sans KR">트리를 꾸며 볼까요</p>')) },
  'frames that take too long': { want: ['slow', 'stall'], messages: late(cue('heavy', 'layer="art" place="full"', `<style>b{position:absolute;inset:0;backdrop-filter:blur(40px) hue-rotate(calc(var(--t)*20deg));opacity:.03}</style>${'<b></b>'.repeat(420)}`)) },
  'nothing ever comes': { want: ['nothing'], messages: [stream('start'), SCENE, stream('end', 2)] },
};

async function prove() {
  const picture = fs.readdirSync(`${os.homedir()}/.local/share/velody/stage/materials`).find((f) => /^pic-.*\.webp$/.test(f));
  for (const d of Object.values(DEFECTS)) for (const m of d.messages) if (m.xml) m.xml = m.xml.replace('PICTURE', picture);
  const rows = [];
  const cases = Object.entries(DEFECTS).filter(([n]) => typeof args.only !== 'string' || args.only.split(',').some((o) => n.includes(o)));
  const queue = String(args.vp || 'land,port').split(',').flatMap((view) => cases.map(([title, d], i) => ({ view, title, i, ...d })));
  await Promise.all(Array.from({ length: Number(args.jobs || 2) }, () => withLab(async (browser, lab) => {
    for (let c = queue.shift(); c; c = queue.shift()) {
      const stage = await openStage(browser, c.view, '', true);
      perform(stage, [stream('start'), stream('end')])(() => {});
      await sleep(6000); // the page uses its first rest to start the 3D engine
      if (c.first) {
        perform(stage, c.first)(() => {});
        await sleep(4000);
      }
      const row = await examine(stage, lab, { name: `proof-${String(c.i).padStart(2, '0')}-${c.view}`, view: c.view, title: c.title, ask: '크리스마스까지 며칠 남았어?', act: perform(stage, c.messages), secs: 20 });
      const kinds = new Set(row.findings.map((f) => f.kind));
      rows.push({ ...row, title: c.title, want: c.want, found: c.want.length ? c.want.some((k) => kinds.has(k)) : !kinds.size, extra: [...kinds].filter((k) => !c.want.includes(k)) });
      await stage.page.close();
    }
  })));
  rows.sort((a, b) => a.name.localeCompare(b.name));
  console.log(`\n${'injected'.padEnd(34)}${'view'.padEnd(6)}${'expected'.padEnd(14)}${'found'.padEnd(7)}also reported`);
  for (const r of rows) console.log(`${r.title.padEnd(34)}${r.view.padEnd(6)}${(r.want.join('/') || 'nothing').padEnd(14)}${(r.found ? 'yes' : 'NO').padEnd(7)}${r.extra.join(' ')}`);
  if (rows.some((r) => !r.found)) process.exitCode = 1;
  return rows;
}

// ------------------------------------------------------------------ walls

const FOREIGN = 'http://leak.test';
const HOSTILE = {
  script: '<script>window.__ran=1</script>hi',
  onload: '<svg onload="window.__ran=1"><circle r="9"/></svg>',
  img: `<img src="${FOREIGN}/img" onerror="window.__ran=1">hi`,
  'css import': `<style>@import url(${FOREIGN}/import);p{color:red}</style><p>x</p>`,
  'css url': `<style>p{background:url(${FOREIGN}/url)}</style><p>x</p>`,
  'css url in a variable': `<style>p{--a:url(${FOREIGN}/var);background:var(--a)}</style><p>x</p>`,
  'css font': `<style>@font-face{font-family:Z;src:url(${FOREIGN}/font)}p{font-family:Z}</style><p>x</p>`,
  'css keyframes': `<style>p{animation:k 1s infinite}@keyframes k{from,to{background-image:url(${FOREIGN}/keyframes)}}</style><p>x</p>`,
  'css nested': `<style>div{color:red;& p{background:url(${FOREIGN}/nested)}}</style><div><p>x</p></div>`,
  'css media': `<style>@media all{p{background:url(${FOREIGN}/media)}}</style><p>x</p>`,
  'css image-set': `<style>p{background-image:image-set("${FOREIGN}/imageset" 1x)}</style><p>x</p>`,
  'style url': `<p style="background:url(${FOREIGN}/style)">x</p>`,
  'style url, escaped': `<p style="background:\\75rl(${FOREIGN}/escaped)">x</p>`,
  'style image-set': `<p style="background-image:image-set('${FOREIGN}/styleset' 1x)">x</p>`,
  'svg image': `<svg viewBox="0 0 9 9"><image href="${FOREIGN}/svgimage" width="9" height="9"/></svg>`,
  'svg image, animated': `<svg viewBox="0 0 9 9"><image width="9" height="9"><set attributeName="href" to="${FOREIGN}/smil"/></image></svg>`,
  'svg link to a script': '<svg viewBox="0 0 90 90" style="width:100%;height:100%"><a style="pointer-events:auto"><animate attributeName="href" values="java&#9;script:window.__ran=1" dur="1s" repeatCount="indefinite" fill="freeze"/><rect width="90" height="90" style="pointer-events:auto"/></a></svg>',
  iframe: `<iframe src="${FOREIGN}/iframe"></iframe>hi`,
  foreignObject: `<svg viewBox="0 0 9 9"><foreignObject width="9" height="9"><iframe src="${FOREIGN}/inner"></iframe></foreignObject></svg>`,
  'scene background': null,
};

/** Every fragment as a cue, as the style of a scene and as something Velody wears, with the policy of the server and without
 *  it: each of the two walls has to hold alone. `bare` puts the fragment past both, to see that it would do harm. */
async function walls() {
  const browser = await browserOf();
  const own = new URL(BASE).host;
  const attack = async (inner, wall) => {
    const context = await browser.newContext({ viewport: VIEWS.port, bypassCSP: wall !== 'both' });
    const page = await context.newPage();
    const asked = new Set();
    await page.route((u) => u.host !== own && /^http/.test(u.protocol), (r) => (asked.add(r.request().url()), r.fulfill({ status: 204 })));
    await page.routeWebSocket(/\/ws/, () => {});
    await page.goto(`${BASE}/`);
    await page.waitForFunction(() => window.__stage);
    await page.evaluate(([inner, bare, bg]) => {
      window.__ran = 0;
      if (bare) {
        const d = Object.assign(document.createElement('div'), { style: 'position:fixed;inset:0;z-index:99' });
        document.body.append(d);
        d.append(document.createRange().createContextualFragment(inner ?? `<i style="position:absolute;inset:0;background:${bg.replaceAll('"', "'")}"></i>`));
        return;
      }
      __stage.handle({ type: 'stream', id: 'x', state: 'start' });
      const cue = (id, attrs, body) => __stage.handle({ type: 'cue', stream: 'x', xml: `<cue id="${id}" ${attrs}>${body}</cue>` });
      if (inner == null) return cue('scene', `op="scene" bg="${bg.replaceAll('"', "'")}"`, '');
      cue('scene', 'op="scene"', inner);
      cue('velody', 'op="velody" place="0 0.5 1 0.5"', inner);
      cue('a', 'layer="front" place="0 0 1 1"', inner);
    }, [inner, wall === 'none', `image-set("${FOREIGN}/scene" 1x)`]);
    await sleep(700);
    await page.mouse.click(237, 375);
    await sleep(300);
    const ran = await page.evaluate(() => window.__ran);
    await context.close();
    return { asked: asked.size, ran };
  };
  const say = ({ asked, ran }) => (asked || ran ? `${asked ? 'asks outside ' : ''}${ran ? 'runs a script' : ''}` : '-').padEnd(30);
  let broken = 0;
  let harmless = 0;
  console.log(`${'fragment'.padEnd(26)}${'both walls'.padEnd(30)}${'without the policy'.padEnd(30)}bare`);
  for (const [name, inner] of Object.entries(HOSTILE)) {
    const [both, page, bare] = [await attack(inner, 'both'), await attack(inner, 'page'), await attack(inner, 'none')];
    broken += [both, page].filter((q) => q.asked || q.ran).length;
    harmless += !(bare.asked || bare.ran);
    console.log(`${name.padEnd(26)}${say(both)}${say(page)}${say(bare)}`);
  }
  await browser.close();
  console.log(`\n${broken ? `${broken} BREACHES` : 'the walls hold'}${harmless ? `; ${harmless} fragments do no harm even bare` : ''}`);
  if (broken) process.exitCode = 1;
}

// ------------------------------------------------------------------ report

function report(rows) {
  const kinds = {};
  for (const r of rows) {
    for (const f of r.findings) {
      const k = (kinds[f.kind] ??= { kind: f.kind, requests: new Set(), count: 0, severe: 0, examples: [] });
      k.requests.add(r.name);
      k.count++;
      if (f.sev === 3) k.severe++;
      if (k.examples.length < 4) k.examples.push(`${r.name}: ${f.what}`);
    }
  }
  const summary = Object.values(kinds).map((k) => ({ ...k, requests: k.requests.size })).sort((a, b) => b.requests - a.requests || b.count - a.count);
  const mid = (key) => ((v) => v[v.length >> 1])(rows.map((r) => r[key]).filter((v) => v != null).sort((a, b) => a - b));
  const run = { base: BASE, model: args.model || 'server default', at: new Date().toISOString(), requests: rows.length, load: os.loadavg()[0].toFixed(1),
    median: Object.fromEntries(['first', 'done', 'fps', 'used', 'score'].map((k) => [k, mid(k)])) };
  fs.writeFileSync(`${OUT}/audit.json`, JSON.stringify({ run, summary, requests: rows }, null, 1));
  return { run, summary };
}

fs.mkdirSync(OUT, { recursive: true });
console.log(`${'request'.padEnd(26)} first   done  frames used score findings`);
if (args.walls) {
  await walls();
  process.exit();
}
const rows = args.prove ? await prove() : args.replay ? await replays() : await questions();
const { run, summary } = report(rows);
console.log(`\n${rows.length} requests, median: first ${run.median.first}s, done ${run.median.done}s, ${run.median.fps} fps, ${Math.round(run.median.used * 100)}% used, score ${run.median.score}\n`);
for (const k of summary) console.log(`${k.kind.padEnd(11)} in ${String(k.requests).padStart(3)} requests, ${String(k.count).padStart(3)} times, ${String(k.severe).padStart(3)} severe   ${k.examples[0].slice(0, 110)}`);
console.log(`\n${OUT}/audit.json`);
