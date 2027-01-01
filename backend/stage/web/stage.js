// The stage. Cues arrive over a WebSocket (or from the app, or from a recording), wait on the clock of the scene, and are
// drawn the moment they are due. Nothing on this stage ever cuts: whatever comes grows out of what is there, by one
// mechanism (`transform`), and everything that moves is driven by one frame loop that stops when nobody is looking.
import { Painter, Velody, VELODY_MOODS } from './velody.js';
import { lipsAt } from './face.js';
import { readFeel, readRows, Score } from './score.js';
import { PIECES, readLook, tailored } from './wardrobe.js';
import { Dancer } from './dance.js';
import { dress, mindGround, ownShadow, pass } from './ground.js';
import { MIDDLE, Pace } from './pace.js';
import { Letters, ready as lettersReady } from './letters.js';
import { shownAt, spell as readSpelling, sungAt } from './spell.js';
import { Lesson } from './lesson.js';
import { Take } from './take.js';
import { Cards, el } from './cards.js';
import { syncCredits } from './credits.js';
import { Queue } from './queue.js';
import { Records } from './records.js';
import { Archive } from './archive.js';
import { Player } from './player.js';
import { Outside } from './outside.js';
import { Way } from './nav.js';

const Q = new URLSearchParams(location.search);
const WATCH = Q.has('watch'); // a big screen that shows what the phone shows: everything comes from there, nothing goes back
const APP = WATCH || Q.get('app') === '1';
const LAYERS = ['back', 'art', 'info', 'text', 'front'];
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const lerp = (a, b, t) => a + (b - a) * t;
const byId = (id) => document.getElementById(id);

const stageEl = byId('stage');
const layerEl = Object.fromEntries(LAYERS.map((l) => [l, stageEl.querySelector(`[data-layer="${l}"]`)]));
const velodySvg = byId('velody');
const dock = byId('dock');
document.body.classList.toggle('app', APP);

/** To the native app; in a plain browser there is nobody to tell. */
const tell = (m) => window.velodyNative?.postMessage(JSON.stringify(m));
const transport = APP && !WATCH ? new Player(byId('player'), tell) : null;
const outside = new Outside(byId('outside'), byId('light'));

// What the page did in this frame, for the account of late ones.
let doing = [];
function did(what, since) {
  const ms = performance.now() - since;
  if (ms < 1) return;
  if (ms > 3) doing.push(`${what} ${Math.round(ms)}`);
  console.timeStamp(`${what} ${ms.toFixed(1)}`); // for whoever is tracing
}

// ------------------------------------------------------------------ geometry

const HUD_H = 44; // the strip of the clock and the gear
let V = { w: 0, h: 0, safe: { x: 0, y: 0, w: 0, h: 0 } };
function measure() {
  const w = innerWidth;
  const h = innerHeight;
  const pad = Math.round(clamp(Math.min(w, h) * 0.04, 14, 32));
  const side = document.body.classList.contains('asked-side') ? Math.min(300, Math.round(w * 0.34)) + 12 : 0;
  const jobs = byId('queue');
  const top = jobs.childElementCount && !document.body.classList.contains('performing') ? Math.ceil(jobs.getBoundingClientRect().bottom) + 8 : HUD_H + 4;
  V = { w, h, safe: { x: pad, y: top, w: w - pad * 2 - side, h: h - top - dock.offsetHeight } };
  velodySvg.setAttribute('viewBox', `0 0 ${w} ${h}`);
}
measure();

/** Whether a song is performed. The safe area is measured again at each turn: the row of the pills takes its room back when no song runs, and gives it to the song while one does. */
function setPerforming(on) {
  if (document.body.classList.contains('performing') === on) return;
  document.body.classList.toggle('performing', on);
  measure();
}

/** `x y w h` in safe-area fractions, or `full`, to a box of whole pixels clipped to the safe area: a drawing in a box with a fraction is painted
 *  anew in every frame in which anything moves. */
function box(place, layer) {
  const s = V.safe;
  if (!place || place === 'full') return layer === 'back' || layer === 'art' ? { x: 0, y: 0, w: V.w, h: V.h, full: true } : { ...s };
  if (place.startsWith('perch ')) {
    const side = Math.min(V.w, V.h), square = Math.max(V.w, V.h);
    const size = Math.round(side * 0.21);
    const dx = Math.min(V.w * 0.26, square * 0.155);
    const dy = Math.min(V.h * 0.22, square * 0.165);
    const x = V.w / 2 + (place.includes('left') ? -dx : dx);
    const y = V.h / 2 + (place.endsWith('low') ? dy : -dy);
    return { x: Math.round(x - size / 2), y: Math.round(y - size / 2), w: size, h: size };
  }
  const n = place.trim().split(/[\s,]+/).map(Number);
  if (n.length !== 4 || n.some((v) => !Number.isFinite(v))) return { ...s };
  const x = clamp(n[0], 0, 1);
  const y = clamp(n[1], 0, 1);
  const w = clamp(n[2], 0.02, 1 - x);
  const h = clamp(n[3], 0.02, 1 - y);
  const [l, t] = [Math.round(s.x + x * s.w), Math.round(s.y + y * s.h)];
  return { x: l, y: t, w: Math.round(s.x + (x + w) * s.w) - l, h: Math.round(s.y + (y + h) * s.h) - t };
}

// ------------------------------------------------------------------ clocks

// The stage's own time in milliseconds. It stands still while the screen is not visible, so everything resumes where it was.
let away = 0;
let leftAt = null;
const tick = () => (leftAt ?? performance.now()) - away;
const wall = () => tick() / 1000;

const media = { audio: null, data: null }; // the song being staged; `audio` only when no app plays it
const song = { id: null, at: 0, when: 0, playing: false }; // the app's player, as last heard
let playback = null;
function controls() {
  if (!transport) return;
  const hidden = transport.root.hidden;
  transport.update(media.data?.id === playback?.id ? media.data : playback, playback);
  if (question && hidden !== transport.root.hidden) place();
}
const songTime = () => song.at + (song.playing ? wall() - song.when : 0);
const staged = () => media.data && (!media.data.id || song.id === media.data.id); // the app plays what is on stage
const playing = () => (APP ? !!staged() && song.playing : !!media.audio && !media.audio.paused);

/** The clock of the moment, in seconds: the song's position (before it sounds nothing of it is due), or the time since it began. */
function now() {
  if (!media.data) return wall() - sceneStart;
  if (!APP) return media.audio?.currentTime ?? 0;
  return staged() && song.id != null ? songTime() : -1;
}

/** The app reports its player about four times a second: small differences are eased away, large ones are a seek. */
function followSong(m) {
  playback = m.id ? m : null;
  controls();
  if (!m.id) { // the app has no song
    account();
    Object.assign(song, { id: null, at: 0, playing: false });
    setPerforming(false);
    if (media.data) rest();
    return;
  }
  const target = m.position / 1000;
  const same = song.id === m.id;
  const error = target - songTime();
  const jump = !same || Math.abs(error) > 0.6;
  const turned = song.playing !== m.playing;
  song.at = jump || !m.playing ? target : songTime() + error * 0.15;
  song.when = wall();
  song.id = m.id;
  song.playing = m.playing;
  setPerforming(playing());
  if (!staged()) return;
  if (jump) base.body.clearance?.reset();
  if (jump && same && error < 0) unsing(target);
  if (jump || turned) sendClock();
}

let clockSent = 0;
function sendClock() {
  clockSent = wall();
  send({ type: 'clock', id: media.data.id, t: Math.round(now() * 1000) / 1000, playing: playing() });
}

// ------------------------------------------------------------------ live signals

const sig = { t: 0, beat: -1, phase: 0, pulse: 0, down: 0, bar: 0, energy: 0, bass: 0, mid: 0, high: 0, onset: 0, section: 0, hit: 0, line: -1, lineP: 0, voice: 0, mic: 0, lips: { k: 0, jaw: 0, width: 0, round: 0, teeth: 0, open: 0 } };
const score = new Score(); // what she plays to the words
const acts = []; // of the plan, as far as it has come: { id, at, mix, look, tint, hold }
let patterns = {}; // pieces of the wardrobe drawn for this moment alone
/** Her acts in the order of the song: again whenever more of the plan or a better measurement of the song has come. */
const rehearse = () => {
  score.set(media.data, acts, (at) => {
    const rest = left(at, 'song');
    return rest == null || !Number.isFinite(rest) ? null : rest + now();
  });
  score.early(Math.max(0, score.last), tailor);
};
const tailor = (look, soon) => base.wardrobe.prepare(look, soon);
const TINT = 12; // s; her colour is who she is in a song, it turns with the story and not with the lines
let tinted = -TINT;
/** One act, `wait` seconds before it is to be at its height. */
function perform(act, wait = 0.25, hold = act.hold ?? 4) {
  const at = wall() + wait;
  if (act.mix) base.feel(act.mix, { at, hold, pull: act.pull });
  if (act.whole) base.wardrobe.become(act.look);
  else for (const [i, l] of (act.look ?? []).entries()) base.wardrobe.due.push({ at: at - 0.12 + i * 0.05, what: [l, hold] });
  if (act.tint && at - tinted > TINT) {
    tinted = at;
    base.setPalette(act.tint);
  }
}
/** An act, many acts as rows, or a piece of the wardrobe, as a cue. */
function cast(el, op, id, stream) {
  const colors = (name) => (el.getAttribute(name) ?? '').match(/#[0-9a-f]{6}/gi) ?? [];
  if (op === 'piece') {
    const name = id.toLowerCase().replace(/[^a-z0-9]/g, '');
    const piece = tailored({ name, at: el.getAttribute('at') ?? 'front', c: colors('colors'), art: el.textContent.trim(), play: el.getAttribute('play') ?? 'bounce' });
    if (piece && !(name in PIECES) && Object.keys(patterns).length < 12) patterns[name] = base.wardrobe.own[name] = piece;
    return;
  }
  const rows = op === 'acts' ? readRows(el.textContent) : [{ at: el.getAttribute('at') ?? 'now', feel: el.getAttribute('feel'), look: (el.getAttribute('look') ?? '').split(/[;,]/), tint: colors('tint'), hold: parseFloat(el.getAttribute('hold')) }];
  for (const { at, feel, look, tint, hold } of rows) {
    const act = { id, at, mix: readFeel(feel), look: look.map((s) => readLook(s, patterns)).filter(Boolean).slice(0, 8), tint: tint.length ? tint : null, hold: hold > 0 ? hold : undefined };
    if (!at.startsWith('word:') && !ofSong(at)) {
      const wait = left(at, stream) ?? 0;
      if (Number.isFinite(wait) && wait > 0.3) later(() => perform(act), (wait - 0.25) * 1000);
      else perform(act);
      continue;
    }
    const old = acts.findIndex((a) => a.id === id && a.at === at);
    if (old >= 0) acts[old] = act;
    else acts.push(act);
  }
  if (media.data) rehearse();
}
const SIGNALS = { t: 't', beat: 'beat', phase: 'phase', pulse: 'pulse', down: 'down', bar: 'bar', energy: 'energy', bass: 'bass', mid: 'mid', high: 'high', onset: 'onset', section: 'section', hit: 'hit', line: 'line', 'line-p': 'lineP', voice: 'voice', mic: 'mic' };
const rising = new Set(); // blows on their way up
const level = { voice: 0, mic: 0, state: 'idle' }; // as the app hears it
let lastBeat = -1;
let lastSection = -1;

function sample(name, t) {
  const m = media.data;
  const arr = m?.beats?.[name];
  if (!arr) return 0;
  const x = clamp(t * m.beats.fps, 0, arr.length - 1);
  const i = Math.floor(x);
  return lerp(arr[i], arr[Math.min(arr.length - 1, i + 1)], x - i);
}

/** The last index whose value is not after `t`, or -1. */
function lastBefore(n, at, t) {
  let lo = -1;
  let hi = n - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (at(mid) <= t) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

function updateSignals(t, dt) {
  const m = media.data;
  const beats = m?.beats;
  sig.t = Math.max(0, t);
  if (beats) {
    const b = beats.beats;
    const i = lastBefore(b.length, (k) => b[k], t);
    if (i >= 0) {
      const down = beats.downbeats;
      const first = down ? down[lastBefore(down.length, (k) => down[k], i)] ?? 0 : i - ((((i - beats.downbeatPhase) % 4) + 4) % 4);
      sig.phase = clamp((t - b[i]) / ((b[i + 1] ?? b[i] + 60 / beats.tempo) - b[i]), 0, 1);
      if (i !== lastBeat && playing()) {
        const strength = 0.5 + sample('bass', t) * 0.5;
        rising.add('pulse');
        if (i === first) rising.add('down');
        for (const v of velodies.values()) v.beat(strength * (v.mood === 'dance' ? 1 : 0.6), i === first);
      }
      lastBeat = i;
      sig.bar = Math.min(1, (i - first + sig.phase) / 4);
    }
    sig.beat = i;
    for (const k of ['energy', 'bass', 'mid', 'high', 'onset']) sig[k] = playing() ? sample(k, t) : sig[k] * Math.exp(-dt * 4);
    const s = Math.max(0, lastBefore(beats.sections.length, (k) => beats.sections[k], t));
    if (s !== lastSection && lastSection >= 0 && playing()) rising.add('hit');
    sig.section = lastSection = s;
  } else if (sig.energy > 0.001) for (const k of ['energy', 'bass', 'mid', 'high', 'onset']) sig[k] *= Math.exp(-dt * 4);
  for (const [name, rate] of [['pulse', 6], ['down', 3.5], ['hit', 3]]) {
    if (!rising.has(name)) sig[name] *= Math.exp(-dt * rate);
    else if ((sig[name] += (1 - sig[name]) * (1 - Math.exp(-dt * 60))) > 0.93) { // some three frames up: felt on the beat, never a flash
      sig[name] = 1;
      rising.delete(name);
    }
  }
  const L = m?.lyrics;
  if (L) {
    const li = (sig.line = lastBefore(L.length, (k) => L[k].t, t + 0.03));
    if (li >= 0) sig.lineP = clamp((t - L[li].t) / ((L[li].end ?? L[li + 1]?.t ?? L[li].t + 4) - L[li].t), 0, 1);
    if (li >= 0 && playing()) lipsAt(L[li], t, sig.lips);
    else sig.lips.k = 0;
  }
  const k = 1 - Math.exp(-dt * 18);
  const sung = level.state === 'idle' && playing() ? sample('vocal', t) : 0; // while a song plays she sings along
  sig.voice += (Math.max(level.voice, sung) - sig.voice) * k;
  sig.mic += (level.mic - sig.mic) * k;
}

/** Which live signals a piece of markup listens to; only those are written, and only on that piece. */
const signalsIn = (text) => Object.keys(SIGNALS).filter((n) => new RegExp(`--${n}(?![\\w-])`).test(text));
class Listener {
  constructor(el, text) {
    this.el = el;
    this.last = signalsIn(text).map((name) => [name, null]);
  }

  write() {
    for (const s of this.last) {
      const v = sig[SIGNALS[s[0]]];
      const text = Number.isInteger(v) ? String(v) : v.toFixed(3);
      if (text !== s[1]) this.el.style.setProperty(`--${s[0]}`, (s[1] = text));
    }
  }
}
/** A shape that is cut out of something, or filtered, is cut again in every frame if it moves or lies between things that move, on a surface of its own. So the picture goes into
 *  a child that lies still in it and is painted once, and the shape itself has only the movement. */
const CUTS = ['clip-path', 'mask', 'filter'];
const PICTURE = [...CUTS, 'background', 'box-shadow', 'border-radius'];
function cutOnce(body) {
  const changes = new Map(); // what its animations change of each thing
  for (const a of body.getAnimations({ subtree: true })) if (!a.effect?.pseudoElement) changes.set(a.effect.target, `${changes.get(a.effect.target) ?? ''} ${a.effect.getKeyframes().flatMap(Object.keys)}`);
  for (const e of body.querySelectorAll(':not(svg, svg *)')) {
    if (e.childNodes.length) continue;
    const cs = getComputedStyle(e);
    if (CUTS.every((p) => /^(none|)$/.test(cs.getPropertyValue(p === 'mask' ? 'mask-image' : p))) || /clip|mask|filter|background/i.test(changes.get(e))) continue;
    if (cs.borderTopWidth !== '0px' || ['::before', '::after'].some((p) => getComputedStyle(e, p).content !== 'none')) continue;
    const inner = document.createElement('i');
    inner.style.cssText = `position:absolute;inset:0;${PICTURE.map((p) => `${p}:${cs.getPropertyValue(p)}`).join(';')}`;
    for (const p of PICTURE) e.style.setProperty(p, p === 'border-radius' ? '0' : 'none', 'important');
    e.style.willChange ||= 'transform'; // a layer that ends at its cut instead of being cut
    e.append(inner);
  }
}
/** The gradients of a drawing live beside the stage. A signal that is written on a cue or the stage goes down to everything in it, and
 *  a gradient that is reached by one is thrown away: whatever it fills would be painted anew in every frame. Null when there is none. */
function gradients(el, cls, css) {
  const own = /stop[^{}]*{[^}]*var\(--(?!c\d|ink|ground)/.test(css) ? [] : [...el.querySelectorAll('linearGradient, radialGradient')].filter((g) => !signalsIn(g.outerHTML).length);
  if (!own.length) return null;
  const home = document.createElement('div');
  home.className = cls;
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.append(...own);
  home.append(svg);
  byId('paints').append(home);
  return home;
}
let sceneListener = null;
let propsListener = null;

// ------------------------------------------------------------------ time expressions

let sceneStart = wall();
const applied = new Map(); // key -> { wall, due } when it was performed and when it had been due
const streams = new Map(); // stream id -> { start, open }

/** What a time expression means, read as generously as it can be: `after:scene + 150ms`, `line:5-.2`, `2s`. Null when it
 *  cannot be read. */
const times = new Map();
function readTime(expr) {
  let t = times.get(expr);
  if (t === undefined) times.set(expr, (t = parseTime(expr.trim())));
  return t;
}
function parseTime(expr) {
  if (/^now$/i.test(expr)) return { kind: 'now', off: 0 };
  // Without a unit it is seconds, unless nobody could mean that many.
  const amount = (sign, n, unit) => (sign === '-' ? -1 : 1) * n * (/^m/i.test(unit ?? '') || (!unit && n >= 50) ? 0.001 : 1);
  const plain = /^([+-]?)\s*(\d*\.?\d+)\s*(ms|msec|s|secs?|seconds?)?$/i.exec(expr);
  if (plain) return { kind: 'start', off: amount(...plain.slice(1)) };
  const [, name, rest] = /^([a-z]+)\s*:\s*(.+)$/i.exec(expr) ?? [];
  if (!name) return null;
  const kind = name.toLowerCase().replace('lyric', 'line');
  let base = rest;
  let off = 0;
  const m = /^(.*?[^\s+-])\s*([+-]|\s)\s*(\d*\.?\d+)\s*(ms|msec|s|secs?|seconds?)?$/i.exec(rest);
  // `after:part-2` is a name, `after:part-0.2` and `after:part-2s` are not.
  if (m && !(kind === 'after' && m[2] === '-' && !m[4] && !m[3].includes('.'))) {
    base = m[1];
    off = amount(m[2], m[3], m[4]);
  }
  if (kind === 'after') return { kind, name: base.replace(/^[#'"]+|['"]+$/g, ''), off };
  const n = parseFloat(base);
  return Number.isFinite(n) && ['t', 'beat', 'bar', 'line', 'section'].includes(kind) ? { kind, n, off } : null;
}
const SONG = new Set(['t', 'beat', 'bar', 'line', 'section']);
const ofSong = (expr) => SONG.has(expr && readTime(expr)?.kind);

const waitsFor = (item) => {
  const t = item.at && readTime(item.at);
  return t?.kind === 'after' ? nameIn(t.name, item.stream) : null;
};
const nameIn = (name, stream) => (name.includes('/') ? name : `${stream}/${name}`);
/** Whether the thing of this name may still come: it waits for something that comes, or its stream is still being written. */
function awaited(name, stream, seen = new Set()) {
  if (seen.has(name)) return false; // a ring of cues that wait for each other
  seen.add(name);
  const item = queue.find((q) => `${q.stream}/${q.id}` === name);
  if (item) {
    const next = waitsFor(item);
    return !next || applied.has(next) || awaited(next, item.stream, seen);
  }
  return !!(streams.get(name.split('/')[0]) ?? streams.get(stream))?.open;
}

/** Seconds until a time expression is due, negative when it has passed; null when it never can be: nobody can read it, or
 *  what it waits for does not come any more. */
function left(expr, stream) {
  const at = readTime(expr);
  if (!at) return null;
  const { kind, n, off } = at;
  if (kind === 'now') return -Infinity;
  if (kind === 'start') return (streams.get(stream)?.start ?? wall()) + off - wall();
  if (kind === 'after') {
    const name = nameIn(at.name, stream);
    const come = applied.get(name)?.wall;
    return come != null ? come + off - wall() : awaited(name, stream) ? Infinity : null;
  }
  if (kind === 't') return n + off - now();
  const { beats, lyrics } = media.data ?? {};
  const of = (list) => list?.[clamp(Math.floor(n), 0, list.length - 1)];
  const t = kind === 'beat' ? of(beats?.beats) : kind === 'line' ? of(lyrics)?.t : kind === 'section' ? of(beats?.sections)
    : beats?.beats[clamp(beats.downbeats ? of(beats.downbeats) : (beats.downbeatPhase || 0) + Math.floor(n) * 4, 0, beats.beats.length - 1)];
  return t != null ? t + off - now() : streams.get(stream)?.open ? Infinity : null;
}
/** When a cue comes. Whatever was written, it does come: what cannot be waited for is due now. */
const due = (item) => (item.at ? left(item.at, item.stream) ?? -Infinity : -Infinity);

// ------------------------------------------------------------------ making markup safe and local

function splitTop(sel) {
  const parts = [];
  let depth = 0;
  let cur = '';
  for (const ch of sel) {
    if (ch === '(' || ch === '[') depth++;
    if (ch === ')' || ch === ']') depth--;
    if (ch === ',' && depth === 0) {
      parts.push(cur);
      cur = '';
    } else cur += ch;
  }
  parts.push(cur);
  return parts.map((s) => s.trim());
}

// Every cue is untrusted: a page that was looked up may have spoken through the model. Only what is listed gets in, and
// styles are judged after the browser has read them, so that no spelling hides an address.
const HTML_TAGS = new Set('div span p h1 h2 h3 h4 h5 h6 b i em strong small sup sub u s mark time br hr ul ol li dl dt dd figure figcaption table thead tbody tfoot tr td th section article header footer main aside q blockquote cite code pre ruby rt rp button'.split(' '));
const SVG_TAGS = new Set('svg g defs symbol use path rect circle ellipse line polyline polygon text tspan textPath title desc linearGradient radialGradient stop pattern clipPath mask marker filter animate animateMotion animateTransform set mpath feBlend feColorMatrix feComponentTransfer feComposite feConvolveMatrix feDiffuseLighting feDisplacementMap feDistantLight feDropShadow feFlood feFuncA feFuncB feFuncG feFuncR feGaussianBlur feMerge feMergeNode feMorphology feOffset fePointLight feSpecularLighting feSpotLight feTile feTurbulence'.split(' '));
const LEADS_OUT = /^(xlink:)?href$/;
const NEVER = /^(on.*|src.*|xlink:.*|data|action|background|poster|cite|ping|target|is|slot|name|form.*|popover.*|command.*|autofocus|tabindex|contenteditable|accesskey)$/;
const unescaped = (css) => css.replace(/\\(?:([0-9a-f]{1,6})\s?|(.))/gis, (_, hex, c) => (hex ? String.fromCodePoint(Math.min(parseInt(hex, 16), 0x10ffff)) : c));
const loads = (css) => /\b(?:url|src)\(\s*(?!["']?#)|\b(?:image-set|image|cross-fade|element|paint)\(/i.test(unescaped(css));
function disarm(style) {
  for (const p of [...style]) if (loads(style.getPropertyValue(p))) style.removeProperty(p);
  if (loads(style.cssText)) style.cssText = ''; // hidden in a shorthand with a variable
}
// What a signal moves gets another size in every frame, and the browser would paint it anew at each of them: whole screens
// sixty times a second, more than a phone has room for, so that parts of the picture stay away. Told beforehand, it paints
// them once and only moves them.
const LIVE = new RegExp(`var\\(--(?:${Object.keys(SIGNALS).join('|')})(?![\\w-])[^()]*\\)`, 'g');
const MOVES = ['transform', 'translate', 'scale', 'rotate'];
function steady(style) {
  if (media.data && style.textShadow.includes('var(--')) style.textShadow = style.textShadow.replace(LIVE, '.5'); // a shadow that moves with the music would paint its word in every frame
  if (media.data && style.mixBlendMode) style.mixBlendMode = ''; // what is mixed with the world behind it needs that world as a picture, in every frame; light with soft edges looks nearly the same without
  if (MOVES.some((p) => style.getPropertyValue(p).includes('var(--'))) style.setProperty('will-change', 'transform');
}
const RULES = [CSSStyleRule, CSSKeyframesRule, CSSKeyframeRule, CSSMediaRule, CSSSupportsRule, CSSContainerRule, CSSLayerBlockRule, CSSNestedDeclarations];

const ROOT = /^(:scope|:root|html|body|#stage)(?![\w-])/;

let scene = null; // { cls, keyframes, css } of the scene style new cues are born under
/** Confines a style sheet: `select` rewrites one selector (or drops it), own keyframes get `prefix`, the scene's keep the scene's. */
function confine(text, prefix, select) {
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(text);
  const own = new Set();
  const names = (rules) => {
    for (const r of rules) {
      if (r instanceof CSSKeyframesRule) own.add(r.name);
      else if (r.cssRules) names(r.cssRules);
    }
  };
  names(sheet.cssRules);
  const rename = (n) => (own.has(n) ? prefix + n : scene?.keyframes.has(n) ? `${scene.cls}_${n}` : n);
  const retarget = (style) => {
    if (style.animationName) style.animationName = style.animationName.split(',').map((n) => rename(n.trim())).join(', ');
    else if (style.animation) style.animation = style.animation.replace(/(?<![\w-])[a-z_][\w-]*(?![\w(-])/gi, rename); // a shorthand with var() has no parts yet
  };
  const visit = (group, inside) => {
    for (let i = group.cssRules.length - 1; i >= 0; i--) {
      const r = group.cssRules[i];
      if (!RULES.some((k) => r instanceof k)) {
        group.deleteRule(i);
        continue;
      }
      const isStyle = r instanceof CSSStyleRule;
      if (r instanceof CSSKeyframesRule) {
        r.name = rename(r.name);
        for (const k of r.cssRules) disarm(k.style);
        continue;
      }
      if (isStyle && !inside) {
        const kept = splitTop(r.selectorText).map(select).filter(Boolean);
        if (!kept.length) {
          group.deleteRule(i);
          continue;
        }
        r.selectorText = kept.join(', ');
      }
      if (r.style) {
        disarm(r.style);
        retarget(r.style);
        steady(r.style);
      }
      if (r.cssRules) visit(r, inside || isStyle);
    }
  };
  visit(sheet, false);
  return { sheet, own, retarget };
}

function sanitize(node) {
  for (const el of [...node.querySelectorAll('*')]) {
    const svg = el.namespaceURI === 'http://www.w3.org/2000/svg';
    const link = el.localName === 'a';
    if (link) {
      el.replaceWith(...el.childNodes);
      continue;
    }
    const moves = svg && /^(animate|set)/.test(el.localName);
    if (!(svg ? SVG_TAGS : HTML_TAGS).has(el.localName) || (el.localName === 'button' && !el.dataset.say && !el.dataset.do) || (moves && !/^(?!on|href|src|style|class|id$)[a-z][\w-]*$/i.test(el.getAttribute('attributeName') ?? 'transform'))) {
      el.remove();
      continue;
    }
    for (const a of [...el.attributes]) {
      const n = a.name.toLowerCase();
      if (n === 'style') {
        disarm(el.style);
        steady(el.style);
      }
      else if (LEADS_OUT.test(n) ? !a.value.trim().startsWith('#') : NEVER.test(n) || loads(a.value)) el.removeAttribute(a.name);
    }
  }
}

let scopes = 0;
/** Takes the styles out of a fragment and makes the rest safe and self-contained: no name in it can meet another cue's. */
function localise(el, cls, id) {
  const styles = [...el.querySelectorAll('style')];
  let css = styles.map((s) => s.textContent).join('\n');
  for (const s of styles) s.remove();
  sanitize(el);
  const ids = new Set([...el.querySelectorAll('[id]')].map((n) => n.id));
  if (ids.size) {
    const local = (s) => s.replace(/#([\w-]+)/g, (all, n) => (ids.has(n) ? `#${cls}_${n}` : all));
    css = local(css);
    for (const n of el.querySelectorAll('*')) for (const a of n.attributes) {
      if (a.name === 'id') a.value = `${cls}_${a.value}`;
      else if (a.value.includes('#')) a.value = local(a.value);
      else if ((a.name === 'begin' || a.name === 'end') && /[a-z]/i.test(a.value)) a.value = a.value.replace(/([\w-]+)\.(begin|end|click)/g, (all, n2, e) => (ids.has(n2) ? `${cls}_${n2}.${e}` : all));
    }
  }
  // A selector does not see out of a <use> copy, so what is copied carries the cue's name itself.
  const copied = [...el.querySelectorAll('use')].map((u) => (u.getAttribute('href') ?? u.getAttribute('xlink:href') ?? '').slice(1)).filter(Boolean);
  for (const n of new Set(copied)) for (const c of el.querySelectorAll(`#${CSS.escape(n)}, #${CSS.escape(n)} *`)) c.classList.add(`${cls}_`);
  const me = new RegExp(`^#${CSS.escape(id)}(?![\\w-])`);
  const safe = confine(css, `${cls}_`, (s) => {
    const root = ROOT.test(s) ? ROOT : me.test(s) ? me : null;
    if (root && /^\s*[+~]/.test(s.replace(root, ''))) return null; // a cue has no neighbours
    const own = root ? s.replace(root, `.${cls}`) : /^\.is-(in|out|now)\b/.test(s) ? `.${cls}${s}` : `.${cls} ${s}`;
    const inner = root ? s.replace(root, '').trim() : s;
    return `${own}${copied.length && inner && !inner.includes('::') ? `, .${cls}_:is(${inner})` : ''}`.replace(/(?<!["'\w])#(?!q\d+_)([a-z_][\w-]*)/gi, `#${cls}_$1`); // parts of a drawing that is still to come
  });
  for (const n of el.querySelectorAll('[style*="animation"]')) safe.retarget(n.style);
  return safe.sheet.cssRules.length ? safe.sheet : null;
}

// ------------------------------------------------------------------ what a cue needs before it can be shown

// Korean typefaces come in a hundred pieces each. As rules in a style sheet they would make the browser spend some 10 ms on
// every style that comes or goes, so a face is only made known when a cue asks for its family.
const faces = fetch('fonts/fonts.css').then((r) => r.text()).then((css) => {
  const families = new Map();
  for (const [, body] of css.matchAll(/@font-face\s*{([^}]*)}/g)) {
    const of = (name) => new RegExp(`${name}:\\s*([^;]+)`).exec(body)?.[1].trim();
    const family = of('font-family').replace(/['"]/g, '');
    if (!families.has(family)) families.set(family, []);
    families.get(family).push([of('src').replace(/url\((['"]?)/, 'url($1fonts/'), { style: of('font-style'), weight: of('font-weight'), unicodeRange: of('unicode-range'), display: 'swap' }]);
  }
  return families;
}).catch(() => new Map()); // without the list there are the fonts of the phone
const known = new Set();
async function know(css) {
  const all = await faces;
  const used = [...all.keys()].filter((f) => f === 'Noto Sans KR' || css.includes(f));
  for (const f of used) if (!known.has(f)) {
    known.add(f);
    for (const [src, how] of all.get(f)) document.fonts.add(new FontFace(f, src, JSON.parse(JSON.stringify(how))));
  }
  return used;
}
know('');

const APART = 14; // so many words of a line are layers of their own; more small ones are painted together
const READ = 2.5; // nothing is on the screen for less than these seconds, unless a song says so
const FONTS_WAIT = 1500; // a slow link shows a stand-in face after this
const WORLD_WAIT = 12000; // a world is not exchanged before its picture is there
const pictures = new Map(); // key -> { img, ready }
const seen = new Set(); // materials that have been on screen, which never fade in twice

const poster = (key) => (key.startsWith('yt-') ? `${key}.jpg` : key.replace(/\.glb$/, '.png'));
function picture(key) {
  let p = pictures.get(key);
  if (!p) {
    const img = Object.assign(new Image(), { alt: '', decoding: 'sync', src: `media/materials/${poster(key)}` });
    p = { img, ready: img.decode().then(() => true, () => (pictures.delete(key), false)) };
    pictures.set(key, p);
  }
  return p;
}
const materials = (el) => [...el.querySelectorAll('[data-material]')].filter((f) => /^[\w.-]+$/.test(f.dataset.material));

/** Loads the very glyphs a cue uses, so that nothing on it changes after it has appeared. Whenever a piece of a typeface arrives the browser
 *  paints the whole page anew; so with the first cue that wears one, what all the lines of the song need of it comes, too. */
function prepare(el) {
  const css = [...el.querySelectorAll('style')].map((s) => s.textContent).join(' ') + el.innerHTML;
  const text = [...new Set(el.textContent)].join('');
  const weights = new Set(['400', ...(css.match(/\b[1-9]00\b/g) ?? []), ...(/bold|<h\d|<b>|<strong/.test(css) ? ['700'] : [])]);
  const sung = [...new Set((media.data?.lyrics ?? []).map((l) => l.text).join(''))].join('');
  const glyphs = know(css + el.getAttribute('fonts') + (scene?.css ?? '')).then((families) => {
    const load = (what) => Promise.allSettled(families.flatMap((f) => [...weights].map((w) => document.fonts.load(`${w} 20px "${f}"`, what))));
    if (sung) load(sung);
    return load(text);
  });
  return Promise.race([glyphs, new Promise((r) => setTimeout(r, FONTS_WAIT))]);
}

const drawings = new Map(); // key -> the finished drawing, from its first use on
const load = async (key) => {
  const r = await fetch(`media/materials/${key}`);
  if (!r.ok) return null;
  const svg = new DOMParser().parseFromString(await r.text(), 'image/svg+xml').documentElement;
  drawings.set(key, svg);
  return svg;
};

/** The picture redrawn in vectors: it lies exactly over the picture and takes its place; its parts obey the cue's own CSS. */
async function redraw(figure, key, cue) {
  const still = figure.querySelector(':scope > img');
  const known = drawings.get(key);
  const drawn = known ?? (await load(key).catch(() => null));
  if (!drawn || drawn.localName !== 'svg') return; // the picture stays
  const paper = drawn.ownerDocument.createElementNS(drawn.namespaceURI, 'g'); // judged in its own inert document: in the page an image loads even unattached
  paper.append(drawn.cloneNode(true));
  const sheet = localise(paper, cue.cls, cue.id);
  const svg = document.importNode(paper.firstElementChild, true);
  if (!known) {
    await still.decode().catch(() => {});
    if (!cue.root.isConnected) return;
  }
  if (sheet) cue.sheets.push(adopt(sheet));
  cue.paints.push(gradients(svg, cue.root.className, ''));
  svg.setAttribute('preserveAspectRatio', `xMidYMid ${figure.dataset.material.startsWith('pic-') ? 'slice' : 'meet'}`);
  figure.append(svg);
  if (!known) await svg.animate([{ opacity: 0 }, {}], { duration: 700, easing: 'ease-in-out' }).finished.catch(() => {});
  still.style.visibility = 'hidden'; // whatever moves now must not leave its picture behind
}

const pace = new Pace(performance.now()); // what this phone can carry

// ------------------------------------------------------------------ cues

const cues = new Map(); // key -> Cue
const queue = []; // cues waiting for their time or their material
const velodies = new Map();
let serial = 0;

const base = new Velody(velodySvg, 'velody', {});
velodies.set('velody', base);
base.dancer = new Dancer();
base.dancer.repertoire.ready.then(() => base.dancer.warm());
const dances = new Map(); // song id -> what the server has chosen for her to dance; it may come before the song
const choreograph = () => base.dancer.repertoire.ready.then(() => media.data ? base.dancer.learn(media.data, dances.get(media.data.id)) : base.dancer.forget());
const middle = () => [V.w / 2, V.h * 0.46, Math.min(V.w, V.h) * 0.13];
base.place(...middle(), true);

/** Reports pieces that reach over the edge of the screen, without measuring anything as long as none does. */
const edge = new IntersectionObserver((list) => {
  for (const e of list) if (e.intersectionRatio < 0.99 && e.boundingClientRect.width > 1) {
    const c = [...cues.values()].find((q) => q.root.contains(e.target));
    if (c) c.outside = true;
  }
}, { rootMargin: '-5px', threshold: [0.5, 0.8, 0.9, 0.96, 1] });

/** Horizontal, then vertical; `top left` says the same as `left top`. */
function sides(align) {
  const [x = 'center', y = 'center'] = (align ?? '').trim().split(/\s+/).filter(Boolean);
  return /^(top|bottom|middle)$/.test(x) || /^(left|right)$/.test(y) ? [y, x] : [x, y];
}
const HALVES = { start: 'flex-start', left: 'flex-start', top: 'flex-start', end: 'flex-end', right: 'flex-end', bottom: 'flex-end' };

/** The checked sheet itself, never its text: written out, Chrome forgets background-clip on every layer but the first. */
function adopt(sheet) {
  document.adoptedStyleSheets.push(sheet);
  return sheet;
}
const disown = (sheet) => document.adoptedStyleSheets.splice(document.adoptedStyleSheets.indexOf(sheet), 1);

/** At once, whatever transitions the stream gave it. */
function hide(el) {
  el.style.transition = 'none';
  el.style.visibility = 'hidden';
}
function show(el) {
  el.style.visibility = '';
  void el.offsetWidth;
  el.style.transition = '';
}

let cleared = -1; // the frame in which the last one was taken away
class Cue {
  constructor(key, stream, el, xml) {
    this.key = key;
    this.stream = stream;
    this.xml = xml;
    this.id = el.getAttribute('id');
    const layer = el.getAttribute('layer');
    this.layer = LAYERS.includes(layer) ? layer : 'info';
    this.read(el);
    this.split = el.getAttribute('split');
    this.lyric = el.hasAttribute('line') ? parseInt(el.getAttribute('line'), 10) : null;
    this.at = el.getAttribute('at');
    this.cls = `q${++scopes}`;
    this.root = document.createElement('div');
    this.root.className = `cue ${this.cls} ${scene?.cls ?? ''}`;
    this.root.dataset.cue = key;
    this.body = document.createElement('div');
    this.body.className = 'v-body';
    this.counts = /:(nth|first|last|only)-|[+~]/.test([...el.querySelectorAll('style')].map((s) => s.textContent).join());
    const sheet = localise(el, this.cls, this.id);
    this.sheets = sheet ? [adopt(sheet)] : [];
    this.root.append(this.body);
    this.body.replaceChildren(...el.childNodes);
    this.born = wall();
    this.leaving = null;
    this.listener = new Listener(this.root, xml);
    this.ages = /--age(?![\w-])/.test(xml);
    this.lives = /--life(?![\w-])/.test(xml);
    this.fixed = /(width|height|font|size|padding|margin|gap|inset|left|right|top|bottom)[^;{}"]*\dpx/.test(xml);
    hide(this.root); // set out of sight; show() when it is performed
    this.furnish();
    this.paints = [gradients(this.body, this.root.className, xml)];
    layerEl[this.layer].append(this.root);
    this.wrap();
    // A cue whose only content is one drawing or one material is artwork: it fills its box instead of being text-fitted.
    this.isArt = !this.words.some((w) => w.parentElement === this.body) && this.body.children.length === 1 && this.body.firstElementChild.matches('svg, [data-material], figure[data-assembly]');
    this.backdrop = this.layer === 'back' && (this.isArt && this.body.firstElementChild.matches('[data-material^="pic-"]')
      || this.body.matches(':has(> div:only-child > [data-material^="pic-"])'));
    this.root.classList.toggle('v-art', this.isArt);
    this.stretches = this.isArt && this.body.firstElementChild.getAttribute('preserveAspectRatio') === 'none';
    this.root.classList.toggle('v-lasting', this.stretches);
    this.root.classList.toggle('v-song', !!media.data);
    this.root.classList.toggle('v-deep', /translate3d|translateZ|rotate(?:X|Y|3d)|preserve-3d/.test(xml));
    this.root.classList.toggle('v-apart', !!media.data && this.units.length > 0 && this.units.length <= APART);
    this.speaks = this.words.length + drawnWords(this).length > 0; // a drawing with words in it says something, too
    this.listener.write();
    this.sing(now());
    this.layout();
    if (media.data && /clip-path|mask|filter/.test(xml)) cutOnce(this.body);
    if (blind()) dress([...this.words, ...drawnWords(this)], paint.ground);
  }

  read(el) {
    if (el.hasAttribute('place') || !this.place) this.place = el.getAttribute('place') || 'full';
    if (el.hasAttribute('fit') || !this.fit) this.fit = el.getAttribute('fit') || 'contain';
    if (el.hasAttribute('align') || !this.align) this.align = sides(el.getAttribute('align'));
    if (el.hasAttribute('out') || !this.out) this.out = parseFloat(el.getAttribute('out')) || 0.35;
    if (el.hasAttribute('until')) [this.until, this.lasts] = [el.getAttribute('until'), null];
  }

  /** Puts the real things into their figures. */
  furnish() {
    for (const f of materials(this.body)) {
      const key = f.dataset.material;
      const { img, ready } = picture(key);
      const own = img.cloneNode();
      own.decoding = 'sync'; // left to the browser's leisure, a picture on a layer of its own may never appear
      if (key.endsWith('.glb')) own.draggable = false; // a hidden poster must not take the drag from the model
      if (key.endsWith('.glb')) f.classList.remove('solid'); // only the renderer can take the poster away
      f.prepend(own);
      if (key.endsWith('.glb')) own.addEventListener('error', () => own.remove(), { once: true });
      if (/^vec-[0-9a-f]+\.svg$/.test(f.dataset.drawing ?? '')) redraw(f, f.dataset.drawing, this);
      if (seen.has(key)) continue;
      own.style.opacity = '0';
      ready.then((ok) => { // arrives softly whenever it is ready
        if (!ok) return (key.endsWith('.glb') ? own : f).remove();
        seen.add(key);
        own.style.opacity = '';
        own.animate([{ opacity: 0, scale: 1.05 }, { opacity: 1, scale: 1 }], { duration: 1100, easing: SOFT });
      });
    }
  }

  /** Every word becomes a piece that can travel on its own; `split` gives the stream its units. */
  wrap() {
    this.words = [];
    this.units = [];
    const walker = document.createTreeWalker(this.body, NodeFilter.SHOW_TEXT);
    const texts = [];
    for (let n = walker.nextNode(); n; n = walker.nextNode()) if (n.textContent.trim() && !n.parentElement.closest('svg')) texts.push(n);
    const styles = new Map(); // read all first, then change
    const read = (p) => {
      if (!styles.has(p)) {
        const cs = getComputedStyle(p);
        styles.set(p, { whole: cs.webkitBackgroundClip.includes('text') ? p : p === this.body ? null : read(p.parentElement).whole, loose: /flex|grid/.test(cs.display) });
      }
      return styles.get(p);
    };
    for (const n of texts) read(n.parentElement);
    for (const n of texts) {
      const p = n.parentElement;
      const { whole, loose } = styles.get(p);
      if (whole) { // letters cut out of a picture stay in one piece with it
        if (!this.words.includes(whole)) this.words.push(whole);
        if (!this.split) continue;
      }
      const pieces = [];
      for (const part of this.split === 'chars' ? [...n.textContent] : n.textContent.split(/(\s+)/)) {
        if (!part) continue;
        if (!part.trim()) {
          pieces.push(part);
          continue;
        }
        const w = document.createElement(this.split ? 'span' : 'v-w');
        w.textContent = part;
        if (this.split) {
          w.className = 'u';
          w.style.setProperty('--i', String(this.units.length));
          this.units.push(w);
        }
        if (!whole) this.words.push(w);
        pieces.push(w);
      }
      if (loose) { // in a flex or grid box a run of text is one item
        const run = document.createElement('v-t');
        run.append(...pieces);
        n.replaceWith(run);
      } else n.replaceWith(...pieces);
    }
    for (const u of this.units) u.style.setProperty('--n', String(this.units.length));
    this.time();
  }

  /** When each unit is sung: measured from the voice where the song knows it, estimated otherwise. */
  time() {
    const L = media.data?.lyrics;
    const line = this.lyric != null && this.units.length ? L?.[this.lyric] : null;
    if (!line) return;
    const texts = this.units.map((u) => u.textContent.replace(/\s/g, ''));
    let at;
    if (line.chars && texts.join('') === line.text.replace(/\s/g, '')) {
      let k = 0;
      at = texts.map((s) => {
        const t = line.chars[k];
        k += [...s].length;
        return t;
      });
    } else {
      const dur = clamp((line.end ?? L[this.lyric + 1]?.t ?? line.t + 4) - line.t, 0.6, 7);
      const weights = texts.map((s) => 1 + s.length * 0.5);
      const total = weights.reduce((a, b) => a + b, 0);
      const spread = Math.min(dur * 0.75, 0.38 * texts.length + 0.3);
      let acc = 0;
      at = weights.map((w) => {
        const t = line.t + (acc / total) * spread;
        acc += w;
        return t;
      });
    }
    this.sung = this.units.map((u, i) => {
      u.style.setProperty('--at', (at[i] - line.t).toFixed(3));
      return { u, t: at[i], on: false };
    });
  }

  sing(t) {
    if (!this.sung) return;
    for (const s of this.sung) if (s.on !== t >= s.t) s.u.classList.toggle('on', (s.on = !s.on));
    const is = sig.line === this.lyric;
    if (this.isNow !== is) this.root.classList.toggle('is-now', (this.isNow = is));
  }

  /** The same drawing in another place, and perhaps for longer: it goes there as it is, nothing of it is painted again. */
  slide(el, xml) {
    this.read(el);
    this.xml = xml;
    if (this.leaving != null) {
      const { opacity } = getComputedStyle(this.root);
      this.leaving = null;
      this.root.classList.remove('is-out');
      this.fade.cancel();
      this.root.animate([{ opacity }, {}], { duration: 300, easing: 'ease-out' });
    }
    const layer = this.root.parentNode; // it lies over all that is there, like a new one, and under what waits for its time
    const over = [...layer.children].slice([...layer.children].indexOf(this.root) + 1);
    const next = over.find((e) => e.style.visibility === 'hidden') ?? null;
    if (over.length && over[0] !== next) layer.moveBefore ? layer.moveBefore(this.root, next) : layer.insertBefore(this.root, next);
    const { x, y, w, h } = this.laid;
    const b = (this.box = box(this.place, this.layer));
    Object.assign(this.root.style, { translate: `${(b.x - x).toFixed(1)}px ${(b.y - y).toFixed(1)}px`, scale: `${(b.w / w).toFixed(4)} ${(b.h / h).toFixed(4)}` });
  }

  layout() {
    const b = (this.box = this.laid = box(this.place, this.layer));
    const world = b.full && this.backdrop;
    this.root.classList.toggle('v-world', world);
    if (world) this.body.style.zoom = '';
    if (this.stretches) this.root.style.translate = this.root.style.scale = '';
    const [ax, ay] = this.align;
    const [w, h] = b.full ? ['100%', '100%'] : [`${b.w}px`, `${b.h}px`]; // the screen is a fraction of a pixel larger than its size in whole ones
    Object.assign(this.root.style, { left: `${b.x}px`, top: `${b.y}px`, width: w, height: h, justifyContent: HALVES[ax] ?? 'center', alignItems: HALVES[ay] ?? 'center' });
    const body = this.body.style;
    body.textAlign = HALVES[ax] === 'flex-start' ? 'left' : HALVES[ax] === 'flex-end' ? 'right' : 'center';
    if (!world && !this.isArt && this.fit === 'none') body.fontSize = `${Math.round(Math.min(b.h, b.w) * 0.12)}px`;
    else if (!world && !this.isArt) this.fill(b, body);
    if (b.full) this.clear();
  }

  fill(b, body) {
    // The largest type at which the content fits the box; the stream sizes in em. Setting type anew is slow, so the type
    // stays as it is while the box shrinks around it; only content with fixed lengths has to be tried at its real size.
    const how = this.set ? 'v-weighing' : 'v-measuring'; // what is on screen already must not lose the thread of its animations
    this.set = true;
    this.root.classList.add(how);
    body.zoom = '';
    let lo = 6;
    let hi = Math.max(8, Math.min(b.h * 1.2, 320));
    let size = clamp(this.size ?? b.h * 0.3, lo, hi);
    const real = this.fixed ? 0 : 40;
    if (real) body.fontSize = `${real}px`;
    else { // what is too large even in the smallest type does not depend on the type
      body.fontSize = `${lo}px`;
      if (this.body.scrollWidth > b.w + 1 || this.body.scrollHeight > b.h + 1) hi = lo;
    }
    for (let was = Infinity; hi - lo > lo * 0.015; ) {
      const k = real ? real / size : 1;
      if (real) Object.assign(this.root.style, { width: `${b.w * k}px`, height: `${b.h * k}px` });
      else body.fontSize = `${size}px`;
      // What hangs over by a fraction of a letter (evened letter-spacing, a glow, a descender) does so at every size.
      const slack = 0.16 * (real || size);
      const [w, h] = [(this.body.scrollWidth - slack) / (b.w * k), (this.body.scrollHeight - slack) / (b.h * k)];
      if (w <= 1.001 && h <= 1.001) lo = size;
      else hi = size;
      const guess = size * (w > 1.001 ? 1 / w : 1 / Math.sqrt(h)) * (lo === size ? 1.01 : 0.995);
      const slow = hi - lo > was / 2; // the guess holds for content that grows with its type
      was = hi - lo;
      size = !slow && guess > lo * 1.004 && guess < hi * 0.996 ? guess : (lo + hi) / 2;
    }
    if (real) Object.assign(this.root.style, { width: `${b.w}px`, height: `${b.h}px` });
    if (hi - 6 < 0.2) { // drawn in fixed lengths larger than its place: it is scaled as a whole
      body.fontSize = '16px';
      const over = Math.max(this.body.scrollWidth / b.w, this.body.scrollHeight / b.h);
      lo = 16 / 0.96;
      body.zoom = String(Math.min(1, 1 / over));
    }
    this.root.classList.remove(how);
    this.size = lo;
    body.fontSize = `${Math.floor(lo * 9.6) / 10}px`;
  }

  /** A world reaches to the edges of the screen; the words in it keep clear of the clock and of the follow-ups. */
  clear() {
    const { y, h } = V.safe;
    for (const e of new Set([...this.words.map((w) => (w.localName === 'v-w' || w.className === 'u' ? w.parentElement : w)), ...drawnWords(this)])) {
      e.style.translate = '';
      const r = e.getBoundingClientRect();
      const off = r.height > h / 2 ? 0 : r.bottom > y + h ? y + h - r.bottom : r.top < y ? y - r.top : 0;
      if (off) e.style.translate = `0 ${(off / (e.getScreenCTM?.().d ?? 1)).toFixed(1)}px`;
    }
  }

  /** Keeps watch over the edge of the screen for as long as the cue stays. */
  guard() {
    if (this.layer === 'back' || this.isArt) return;
    this.watched = this.units.length ? this.units : [...this.body.children];
    for (const e of this.watched) edge.observe(e);
  }

  frame(t) {
    const w = wall();
    if (this.leaving != null) {
      if (w - this.leaving >= this.out && this.fade?.playState !== 'running' && cleared !== frames) { // a slow frame can start a fade late
        cleared = frames; // clearing up takes time and nobody sees it: one in a frame
        this.gone();
        return false;
      }
    } else {
      if (this.enterAt && w >= this.enterAt) this.enter();
      if (this.until && this.rest() <= 0) this.leave();
      if (this.outside && w > (this.settled ?? 0)) this.tuck(w);
    }
    const still = !pace.has.drift && (this.layer === 'back' || this.layer === 'art') && this.shown && w - this.shown > 1.5;
    if (!!this.still !== !!still) this.hold(still);
    if (still) return true;
    this.listener.write();
    if (this.ages) this.root.style.setProperty('--age', (w - this.born).toFixed(3));
    if (this.lives && this.until) {
      const rest = this.rest();
      this.root.style.setProperty('--life', clamp((w - this.born) / Math.max(0.01, w - this.born + Math.max(0, rest)), 0, 1).toFixed(3));
    }
    this.sing(t);
    return true;
  }

  /** A world that stands still: its endless movements pause, and the music does not move it. */
  hold(still) {
    this.still = still;
    for (const a of this.root.getAnimations({ subtree: true })) if (a.effect?.getComputedTiming().iterations === Infinity) still ? a.pause() : a.play();
  }

  /** Seconds it still has on the screen. An end that cannot be read, or that is the beginning, is no end. */
  rest() {
    if (this.lasts != null) return this.lasts - wall();
    const end = this.until ? left(this.until, this.stream) : null;
    return end === -Infinity ? Infinity : end ?? Infinity;
  }

  /** Shrinks and shifts the cue into the screen, by a movement of its own. */
  tuck(w) {
    this.outside = false;
    let l = Infinity, r = -Infinity, a = Infinity, b = -Infinity;
    for (const e of this.watched ?? []) {
      const q = e.getBoundingClientRect();
      if (q.width < 1) continue;
      l = Math.min(l, q.left); r = Math.max(r, q.right); a = Math.min(a, q.top); b = Math.max(b, q.bottom);
    }
    const m = 6;
    if (!(r > l) || (l >= m - 1 && r <= V.w - m + 1 && a >= m - 1 && b <= V.h - m + 1)) return;
    const f = Math.min(1, (V.w - 2 * m) / (r - l), (V.h - 2 * m) / (b - a));
    const [hw, hh] = [((r - l) / 2) * f, ((b - a) / 2) * f];
    const s = (this.shift ??= { k: 1, x: 0, y: 0 });
    s.k *= f;
    s.x += clamp((l + r) / 2, m + hw, V.w - m - hw) - (l + r) / 2;
    s.y += clamp((a + b) / 2, m + hh, V.h - m - hh) - (a + b) / 2;
    this.root.style.scale = s.k.toFixed(3);
    this.root.style.translate = `${s.x.toFixed(1)}px ${s.y.toFixed(1)}px`;
    this.settled = w + 0.4;
    this.outside = true; // look again when the movement has ended
  }

  /** Enters on its own: the stream's entrance under a short fade, or a soft one when it wrote none. */
  enter() {
    this.enterAt = null;
    show(this.root); // commits the state before entering, so transitions have a start
    this.root.classList.add('is-in');
    const plain = !finite(this.root).length;
    this.root.animate([plain && !this.box.full ? { opacity: 0, translate: '0 14px', scale: 0.985 } : { opacity: 0 }, {}], { duration: plain ? 620 : 420, easing: plain ? SOFT : 'ease-out' });
    this.guard();
  }

  leave() {
    if (this.leaving != null) return;
    this.leaving = wall();
    this.root.classList.add('is-out');
    this.fade = this.root.animate([{}, { opacity: 0 }], { duration: this.out * 1000, easing: 'ease-in', fill: 'forwards' });
  }

  gone() {
    this.sheets.forEach(disown);
    for (const p of this.paints) p?.remove();
    for (const e of this.watched ?? []) edge.unobserve(e);
    for (const x of this.root.getAnimations({ subtree: true })) x.cancel(); // one that was paused would keep all of it in memory
    this.root.remove();
  }
}

// ------------------------------------------------------------------ seamless transformation
// Whatever takes the place of something else is made out of it. The same word, photo, film or thing travels; shapes
// become shapes; text without a successor is gone before other text arrives in its place; matter crosses over matter.

const STILL = matchMedia('(prefers-reduced-motion: reduce)').matches;
const MORPH = STILL ? 260 : 900;
const EASE = 'cubic-bezier(.45,.05,.15,1)';
const SOFT = 'cubic-bezier(.2,.9,.2,1)';
const GEOMETRY = 'path,circle,ellipse,rect,polygon,polyline,line';
const HIDDEN_ART = 'defs,clipPath,mask,pattern,marker,symbol';
for (const [name, initialValue] of [['--c1', '#9fe8ff'], ['--c2', '#b8a6ff'], ['--c3', '#ff9ec7'], ['--c4', '#ffe08a'], ['--c5', '#ffffff'], ['--ink', '#f3f5ff'], ['--ground', '#0a0c16']]) {
  CSS.registerProperty({ name, syntax: '<color>', inherits: true, initialValue });
}
CSS.registerProperty({ name: '--vx', syntax: '<number>', inherits: false, initialValue: '1' });

const finite = (el) => el.getAnimations({ subtree: true }).filter((a) => a.playState === 'running' && a.effect?.getComputedTiming().iterations !== Infinity);
const centre = (r) => [r.left + r.width / 2, r.top + r.height / 2];
const meets = (a, b, m = 2) => a.left < b.right - m && b.left < a.right - m && a.top < b.bottom - m && b.top < a.bottom - m;
const apart = (a, b) => {
  const [ax, ay] = centre(a);
  const [bx, by] = centre(b);
  return Math.hypot(ax - bx, ay - by) / Math.max(V.w, V.h) + Math.abs(Math.log((a.width * a.height + 60) / (b.width * b.height + 60))) * 0.12;
};

/** How an element really stands on the screen: the turning and scaling of everything around it, and its true opacity. */
function stance(el, memo) {
  if (!el || el === stageEl) return { m: new DOMMatrix(), o: 1 };
  let s = memo.get(el);
  if (!s) {
    const up = stance(el.parentElement, memo);
    const cs = getComputedStyle(el);
    let m = up.m;
    if (cs.zoom !== '1') m = m.scale(+cs.zoom);
    if (cs.rotate !== 'none') m = m.rotate(parseFloat(cs.rotate) || 0);
    if (cs.scale !== 'none') {
      const [x, y = x] = cs.scale.split(' ').map(Number);
      m = m.scale(x, y);
    }
    if (cs.transform !== 'none') {
      const t = new DOMMatrix(cs.transform);
      m = m.multiply(new DOMMatrix([t.a, t.b, t.c, t.d, 0, 0]));
    }
    s = { m, o: up.o * cs.opacity };
    memo.set(el, s);
  }
  return s;
}
const strength = (m) => Math.sqrt(Math.abs(m.a * m.d - m.b * m.c)) || 1;
const turn = (m) => (Math.atan2(m.b, m.a) * 180) / Math.PI;

function wordState(el, memo) {
  const r = el.getBoundingClientRect();
  const cs = getComputedStyle(el);
  const { m, o } = stance(el, memo);
  const drawn = el.namespaceURI !== el.ownerDocument.documentElement.namespaceURI;
  const px = parseFloat(cs.fontSize);
  return {
    el, r, m, drawn, text: el.textContent.trim(), o: cs.visibility === 'hidden' ? 0 : o, size: drawn ? r.height : px * strength(m), color: drawn ? cs.fill : cs.color,
    look: [cs.fontFamily, cs.fontWeight, cs.fontStyle, ownShadow(el, cs), cs.webkitTextStroke, cs.webkitBackgroundClip, (parseFloat(cs.letterSpacing) / px || 0).toFixed(2)].join('|'),
  };
}
const drawnWords = (cue) => [...cue.body.querySelectorAll('svg text')].filter((e) => !e.closest(HIDDEN_ART) && e.textContent.trim());

function thingState(f, memo) {
  const cs = getComputedStyle(f);
  const { o, m } = stance(f, memo);
  const img = f.querySelector(':scope > img');
  return {
    f, r: f.getBoundingClientRect(), o: cs.visibility === 'hidden' ? 0 : o, s: strength(m), filter: cs.filter, img, come: img ? +getComputedStyle(img).opacity : 1,
    fit: img ? getComputedStyle(img).objectFit : 'cover',
    radii: ['TopLeft', 'TopRight', 'BottomRight', 'BottomLeft'].map((c) => {
      const v = cs[`border${c}Radius`];
      return v.includes('%') ? (parseFloat(v) / 100) * Math.min(f.offsetWidth, f.offsetHeight) : parseFloat(v);
    }),
    mask: cs.maskImage === 'none' ? null : Object.fromEntries(['maskImage', 'maskSize', 'maskPosition', 'maskRepeat', 'maskOrigin', 'maskClip'].map((p) => [p, cs[p]])),
  };
}

/** Every colour in a computed image, brought in (or out) by --vx. */
const veil = (image, to = 'transparent') => image.replace(/rgba?\([^)]*\)|color\([^)]*\)/g, (c) => `color-mix(in srgb, ${c} calc(var(--vx) * 100%), ${to})`);

/** Wears styles that depend on --vx while --vx goes from 0 to 1. (Inside keyframes a variable would be read only once.) */
function vary(el, styles, timing) {
  const own = Object.fromEntries(Object.keys(styles).map((p) => [p, el.style[p]]));
  Object.assign(el.style, styles);
  const back = () => Object.assign(el.style, own);
  el.animate([{ '--vx': 0 }, { '--vx': 1 }], timing).finished.then(back, back);
}

/** The same photo, film or thing in both moments: one object that moves, and whose picture is never distorted. */
function travel(from, to, ms) {
  const [a, b] = [from.r, to.r];
  const [ac, bc] = [centre(a), centre(b)];
  const cover = (s) => {
    const { naturalWidth: w, naturalHeight: h } = to.img ?? {};
    if (!w) return 1;
    return (s.fit === 'cover' ? Math.max : Math.min)(s.r.width / w, s.r.height / h);
  };
  const [ka, kb] = [cover(from), cover(to)];
  const outer = [];
  const inner = [];
  for (let i = 0; i <= 24; i++) {
    const p = i / 24;
    const e = p < 0.5 ? 4 * p * p * p : 1 - (-2 * p + 2) ** 3 / 2;
    const sx = lerp(a.width, b.width, e) / b.width;
    const sy = lerp(a.height, b.height, e) / b.height;
    const k = lerp(ka, kb, e) / kb;
    const radii = to.radii.map((r, n) => lerp((from.radii[n] * from.s) / to.s, r, e));
    outer.push({ translate: `${((lerp(ac[0], bc[0], e) - bc[0]) / to.s).toFixed(2)}px ${((lerp(ac[1], bc[1], e) - bc[1]) / to.s).toFixed(2)}px`, scale: `${sx.toFixed(5)} ${sy.toFixed(5)}`,
      borderRadius: `${radii.map((r) => `${(r / sx).toFixed(2)}px`).join(' ')} / ${radii.map((r) => `${(r / sy).toFixed(2)}px`).join(' ')}` });
    inner.push({ scale: `${(k / sx).toFixed(5)} ${(k / sy).toFixed(5)}` });
  }
  const timing = { duration: ms, easing: 'linear' };
  to.f.animate(outer, timing);
  if (!to.f.dataset.material.endsWith('.glb')) for (const c of to.f.querySelectorAll(':scope > img, :scope > svg')) c.animate(inner, timing);
  if (from.come < 0.98 && !to.f.dataset.material.endsWith('.glb')) to.img?.animate([{ opacity: from.come }, {}], { duration: 1100 * (1 - from.come), easing: 'ease-out' }); // still arriving
  if (from.o < 0.98) to.f.animate([{ opacity: from.o }, {}], { duration: ms * 0.6, easing: 'ease-out' });
  if (from.filter !== to.filter) to.f.animate([{ filter: from.filter }, { filter: to.filter }], { duration: ms, easing: EASE });
  const masks = [from.mask && { ...from.mask, maskImage: from.mask.maskImage.replace(/rgba?\([^)]*\)|color\([^)]*\)/g, (c) => `color-mix(in srgb, #000 calc(var(--vx) * 100%), ${c})`) }, to.mask && { ...to.mask, maskImage: veil(to.mask.maskImage, '#000') }].filter(Boolean);
  if (masks.length) {
    const both = { ...Object.fromEntries(Object.keys(masks[0]).map((p) => [p, masks.map((m) => m[p]).join(', ')])), maskComposite: 'intersect' };
    vary(to.f, both, { duration: ms, easing: EASE });
  }
}

/** What puts the middle of a word on a point of the screen, `k` times as large. Drawn text turns and grows around the origin
 *  of its drawing, set text around its own middle. */
function shift(w, [x, y], k, memo) {
  const [ax, ay] = centre(w.r);
  let q;
  if (w.drawn) {
    const back = DOMMatrix.fromMatrix(w.el.parentNode.getScreenCTM()).inverse();
    const [a, b] = [back.transformPoint(new DOMPoint(x, y)), back.transformPoint(new DOMPoint(ax, ay))];
    const own = parseFloat(w.el.style.translate.split(' ')[1]) || 0; // see clear()
    q = { x: a.x - k * b.x, y: a.y - k * (b.y - own) };
  } else {
    const { m } = stance(w.el.parentElement, memo);
    q = new DOMMatrix([m.a, m.b, m.c, m.d, 0, 0]).inverse().transformPoint(new DOMPoint(x - ax, y - ay));
  }
  return { translate: `${q.x.toFixed(2)}px ${q.y.toFixed(2)}px`, scale: k.toFixed(4) };
}

/** A word that is in both moments goes from where it was to where it will be. Another typeface crosses over on the way. */
function carryWord(from, to, memo, ms) {
  pass(from.el, to.el);
  const k = from.size / to.size;
  const start = shift(to, centre(from.r), k, memo);
  const angle = to.drawn || from.drawn ? 0 : turn(from.m) - turn(to.m);
  if (Math.abs(angle) > 0.1) start.rotate = `${angle.toFixed(2)}deg`;
  const timing = { duration: ms, easing: EASE };
  if (from.look === to.look && from.drawn === to.drawn) {
    if (from.color !== to.color) start[to.drawn ? 'fill' : 'color'] = from.color;
    to.el.animate([start, {}], timing);
    if (from.o < to.o - 0.02) to.el.animate([{ opacity: from.o / (to.o || 1) }, {}], { duration: ms * 0.5, easing: 'ease-out' });
    hide(from.el);
    return;
  }
  const cross = { duration: ms * 0.34, delay: ms * 0.14, easing: 'linear', fill: 'both' };
  from.el.animate([{}, shift(from, centre(to.r), 1 / k, memo)], { ...timing, fill: 'forwards' });
  from.el.animate([{}, { opacity: 0 }], cross);
  to.el.animate([start, {}], timing);
  to.el.animate([{ opacity: 0 }, {}], { ...cross, fill: 'backwards' });
}

/** Everything on the way from the kept pieces up to the body. */
function pathTo(kept, body) {
  const path = new Set();
  for (const k of kept) for (let e = k.parentElement; e && e !== body && !path.has(e); e = e.parentElement) path.add(e);
  return path;
}
const drawing = 'svg, [data-material]';

const LOOKS = ['backgroundImage', 'backgroundColor', 'borderColor', 'borderWidth', 'boxShadow', 'maskImage', 'mixBlendMode', 'filter', 'fill', 'stroke'];
const looks = (el) => {
  const cs = getComputedStyle(el);
  return LOOKS.map((p) => cs[p]).join('|');
};
const same = (a, b, within = 3) => ['left', 'top', 'right', 'bottom'].every((k) => Math.abs(a[k] - b[k]) < within);
const inPlace = (a, b) => same(a, b)
  || (b.left <= 0 && b.top <= 0 && b.right >= V.w && b.bottom >= V.h);

/** Matter that both versions of a cue have, unchanged and in the same place: it simply stays, in the middle of its movement. */
function twins(from, to, memo) {
  // With the gradients, masks and shapes it names: the same words can mean another paint.
  const written = (el, cls) => {
    const names = [...new Set([...el.outerHTML.matchAll(/#([\w-]+)/g)].map((m) => m[1]))];
    return [el, ...names.map((n) => el.ownerDocument.getElementById(n)).filter(Boolean)].map((e) => e.outerHTML).join('').replaceAll(cls, '');
  };
  const mute = (el) => !el.textContent.trim() && !el.matches('[data-material], img, video, defs') && !el.querySelector('[data-material]');
  const old = new Map();
  for (const el of from.body.querySelectorAll('*')) if (mute(el)) {
    const k = written(el, from.cls);
    if (!old.has(k)) old.set(k, []);
    old.get(k).push(el);
  }
  const pairs = [];
  const walk = (node) => {
    for (const el of node.children) {
      const list = mute(el) && old.get(written(el, to.cls));
      const i = list ? list.findIndex((o) => looks(o) === looks(el) && stance(o, memo).o > 0.95 * stance(el, memo).o && inPlace(o.getBoundingClientRect(), el.getBoundingClientRect())) : -1;
      if (i >= 0) pairs.push([list.splice(i, 1)[0], el]);
      else walk(el);
    }
  };
  walk(to.body);
  return pairs;
}
function stay(from, to) {
  const [a, b] = [from, to].map((el) => el.getAnimations({ subtree: true }));
  if (a.length === b.length) b.forEach((x, i) => (x.currentTime = a[i].currentTime));
  hide(from);
}

/** The new matter around the kept pieces arrives: as few large pieces as possible, each fading as one. */
function arrive(node, kept, path, grounds, going, moving, ms, n = { text: 0 }) {
  for (const el of node.children) {
    if (kept.has(el) || el.localName === 'defs') continue;
    if (path.has(el)) {
      const r = el.getBoundingClientRect();
      const same = grounds.find((o) => looks(o) === looks(el) && inPlace(o.getBoundingClientRect(), r));
      if (same) Object.assign(same.style, { background: 'none', borderColor: 'transparent', boxShadow: 'none' }); // one ground is enough
      else arriveBox(el, ms);
      arrive(el, kept, path, grounds, going, moving, ms, n);
      continue;
    }
    const text = el.textContent.trim() && !el.closest('svg') && !el.matches(drawing) && !el.querySelector(drawing);
    if (text) {
      const r = el.getBoundingClientRect();
      const wait = ms * (moving.some((g) => meets(g, r)) ? 0.42 : going.some((g) => meets(g, r)) ? 0.15 : 0.05);
      // Moving a box makes it the frame of everything placed freely inside it, so only plain runs of words rise.
      el.animate([el.querySelector(':not(v-w, .u)') ? { opacity: 0 } : { opacity: 0, translate: '0 .3em' }, {}], { duration: ms * 0.5, delay: wait + Math.min(n.text++, 8) * 40, easing: SOFT, fill: 'backwards' });
    } else el.animate([{ opacity: 0 }, {}], { duration: ms * 0.6, delay: el.localName === 'text' ? ms * 0.24 : ms * 0.05, easing: 'ease-in-out', fill: 'backwards' });
  }
}

/** The ground of a box whose content is being kept: its colours, edges, shadow and decorations come in without it. */
function arriveBox(el, ms) {
  if (!(el instanceof HTMLElement)) return;
  const cs = getComputedStyle(el);
  const timing = { duration: ms * 0.6, easing: 'ease-in-out' };
  const start = {};
  if (cs.backgroundColor !== 'rgba(0, 0, 0, 0)') start.backgroundColor = 'transparent';
  if (cs.borderStyle !== 'none') start.borderColor = 'transparent';
  if (cs.boxShadow !== 'none') start.boxShadow = 'none';
  if (Object.keys(start).length) el.animate([start, {}], timing);
  if (cs.backgroundImage !== 'none' && !cs.webkitBackgroundClip.includes('text')) {
    vary(el, { backgroundImage: veil(cs.backgroundImage) }, timing);
  }
  for (const pseudoElement of ['::before', '::after']) if (getComputedStyle(el, pseudoElement).content !== 'none') el.animate([{ opacity: 0 }, {}], { ...timing, pseudoElement });
}

/** What has no place in the next moment goes: words at once, matter while the new covers it. */
function letGo(cue, kept, ms, late, whole = false) {
  if (cue.leaving != null) return;
  const path = pathTo(kept, cue.body);
  const depart = (node) => {
    if (whole) return; // the cue goes as one
    for (const el of node.children) {
      if (kept.has(el) || el.matches('[data-material]')) continue;
      const mixed = path.has(el) || el.matches('svg') || el.querySelector(drawing);
      if (mixed) depart(el);
      else if (el.textContent.trim()) el.animate([{}, { opacity: 0, ...(el.closest('svg') || el.querySelector(':not(v-w, .u)') ? {} : { translate: '0 -.18em' }) }], { duration: ms * 0.18, easing: 'ease-out', fill: 'forwards' });
      else if (el.closest('svg') && el.children.length) depart(el);
    }
  };
  depart(cue.body);
  cue.leaving = wall();
  cue.out = ms / 1000;
  cue.fade = cue.root.animate([{}, { opacity: 0 }], { duration: whole ? ms : ms * 0.55, delay: ms * late, easing: whole ? 'ease-in' : 'ease-in-out', fill: 'both' });
}

const shares = (a, b) => materials(a.body).some((f) => materials(b.body).some((g) => g.dataset.material === f.dataset.material));
/** Cues on their way out that still show a real thing the new one needs. */
const others = (to, sources) => [...cues.values()].filter((o) => o !== to && !sources.includes(o) && o.leaving != null && shares(o, to));

/** Makes `to` out of what is there. `before` is the cue it replaces, `past` everything else that gives way to it. */
function transform(before, past, to) {
  const ms = to.lyric != null ? 450 : MORPH;
  const memo = new Map();
  const sources = [...(before ? [before] : []), ...past];
  const words = sources.flatMap((c) => [...c.words, ...drawnWords(c)]).map((w) => wordState(w, memo)).filter((w) => w.r.width * w.r.height > 0 && w.o > 0.03);
  const things = sources.concat(others(to, sources)).flatMap((c) => materials(c.body)).map((f) => thingState(f, memo)).filter((f) => f.r.width * f.r.height > 0 && f.o > 0.03);
  const shapes = before ? drawable(before).map((e) => shapeState(e, memo)) : [];
  for (const c of sources) for (const a of finite(c.root)) a.pause(); // the past holds the pose it was seen in

  // The new one stands in its final state while it is measured.
  to.root.classList.add('is-in');
  for (const a of finite(to.root)) a.finish();
  const nextWords = [...to.words, ...drawnWords(to)].map((w) => wordState(w, memo)).filter((w) => w.r.width * w.r.height > 0);
  const nextThings = materials(to.body).map((f) => thingState(f, memo)).filter((f) => f.r.width * f.r.height > 0);

  const pairs = [];
  for (const w of nextWords) {
    let best = null;
    for (const o of words) {
      if (o.used || o.text !== w.text) continue;
      const d = apart(o.r, w.r);
      if ((w.text.length > 1 || d < 0.2) && (!best || d < best.d)) best = { o, d };
    }
    if (best) {
      best.o.used = true;
      pairs.push([best.o, w]);
    }
  }
  const moves = [];
  for (const f of nextThings) {
    const o = things.find((q) => !q.used && q.f.dataset.material === f.f.dataset.material);
    if (o) {
      o.used = true;
      moves.push([o, f]);
    }
  }
  const staying = before ? twins(before, to, memo) : [];
  const still = new Set(staying.flat());
  const isStill = (el) => still.has(el) || [...still].some((t) => t.contains(el));
  const forms = shapes.length ? pairShapes(shapes.filter((q) => !isStill(q.el)), drawable(to).filter((e) => !isStill(e)), before.id === to.id, memo) : [];

  if (!before && !pairs.length && !moves.length) { // nothing to grow out of: it makes its own entrance, once there is room
    to.root.classList.remove('is-in');
    const fading = [...cues.values()].filter((c) => c.leaving != null && c.leaving + c.out * 0.7 > wall()).flatMap((c) => c.words.map((w) => ({ r: w.getBoundingClientRect() })));
    const room = words.concat(fading).some((w) => nextWords.some((n) => meets(w.r, n.r)));
    for (const c of past) letGo(c, new Set(), 320, 0, true); // gone just as the new words are there
    if (room) {
      hide(to.root);
      to.enterAt = wall() + 0.15;
    } else to.enter();
    return;
  }

  const kept = new Set([...pairs.map(([, w]) => w.el), ...moves.map(([, f]) => f.f), ...forms.map(([, s]) => s.el), ...staying.map(([, n]) => n)]);
  const used = new Set([...pairs.map(([o]) => o.el), ...moves.map(([o]) => o.f), ...forms.map(([o]) => o.el), ...staying.map(([o]) => o)]);
  const going = words.filter((w) => !w.used).map((w) => w.r);
  for (const [o, w] of pairs) carryWord(o, w, memo, ms);
  for (const [o, f] of moves) {
    // Caught half arrived and staying where it is, it goes on arriving over itself: two halves would cover more than one.
    const over = o.o < 0.98 && same(o.r, f.r, 20); // an entrance begins that far away
    travel(over ? { ...o, o: 0 } : o, f, ms);
    if (!over) hide(o.f);
  }
  // A word that changes its place sweeps over everything between: new words come up there after it has passed.
  const moving = pairs.filter(([o, w]) => !meets(o.r, w.r)).map(([{ r: a }, { r: b }]) => {
    const [x, y] = [Math.min(a.left, b.left), Math.min(a.top, b.top)];
    return new DOMRect(x, y, Math.max(a.right, b.right) - x, Math.max(a.bottom, b.bottom) - y);
  });
  const grounds = before ? [...pathTo(used, before.body)].filter((e) => e instanceof HTMLElement && stance(e, memo).o > 0.95) : [];
  arrive(to.body, kept, pathTo(kept, to.body), grounds, going, moving, ms);
  for (const [o, n] of staying) stay(o, n);
  for (const [o, s] of forms) becomeShape(o, s, ms, to);
  const covers = to.box.full && (nextThings.length || drawable(to).some((e) => e.getBoundingClientRect().width >= V.w * 0.9));
  for (const c of sources) letGo(c, used, ms, covers ? 0.45 : 0.08);
  to.guard();
}

// ---- shapes that become shapes

const POINTS = 48;
const ghosts = [];
const drawable = (cue) => [...cue.body.querySelectorAll(GEOMETRY)].filter((e) => !e.closest(`${HIDDEN_ART},[data-material]`));

function shapeState(el, memo) {
  const cs = getComputedStyle(el);
  const filled = cs.fill !== 'none';
  return { el, r: el.getBoundingClientRect(), filled, paint: filled ? cs.fill : cs.stroke, cs, o: stance(el, memo).o };
}

/** Evenly spaced points along an outline, in the shape's own coordinates. */
function outline(el, closed) {
  const length = el.getTotalLength();
  if (!(length > 0)) return null;
  const pts = [];
  for (let i = 0; i < POINTS; i++) {
    const p = el.getPointAtLength((length * i) / (closed ? POINTS : POINTS - 1));
    pts.push([p.x, p.y]);
  }
  return pts;
}
const placed = (pts, m) => pts.map(([x, y]) => [m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f]);

function pairShapes(old, fresh, same, memo) {
  const most = V.w * V.h * (same ? 1.2 : 0.3);
  // What a filter or a mask makes of a shape is not in its outline: such a shape fades instead.
  const bare = (o) => ['filter', 'maskImage', 'clipPath'].every((k) => o.cs[k] === 'none');
  const object = (o) => bare(o) && Math.max(o.r.width, o.r.height) >= 4 && o.r.width * o.r.height < most;
  const pool = old.filter((o) => object(o) && (o.o > 0.03 || ghosts.some((g) => g.el === o.el)));
  const next = fresh.map((e) => shapeState(e, memo)).filter(object).sort((a, b) => b.r.width * b.r.height - a.r.width * a.r.height);
  const pairs = [];
  for (const s of next) {
    if (pairs.length >= 22) break;
    let best = null;
    for (const q of pool) {
      if (q.used || q.filled !== s.filled) continue;
      const d = apart(q.r, s.r);
      if (d < 0.5 && (!best || d < best.d)) best = { q, d };
    }
    if (!best) continue;
    best.q.used = true;
    const ghost = ghosts.find((g) => g.el === best.q.el); // it may itself still be on its way
    const a = ghost ? ghost.now : outline(best.q.el, s.filled);
    const b = outline(s.el, s.filled);
    const m = s.el.getScreenCTM();
    if (!a || !b || !m || !(m.a * m.d - m.b * m.c)) continue;
    best.q.outline = ghost ? a : placed(a, best.q.el.getScreenCTM());
    s.outline = b;
    s.screen = m;
    pairs.push([best.q, s]);
  }
  return pairs;
}

function becomeShape(o, s, ms, to) {
  let start = o.outline;
  const b = placed(s.outline, s.screen);
  if (s.filled) { // closed outlines: same winding, and the starting point that travels least
    const area = (p) => p.reduce((q, c, i) => q + c[0] * p[(i + 1) % POINTS][1] - p[(i + 1) % POINTS][0] * c[1], 0);
    if (area(start) * area(b) < 0) start = [...start].reverse();
    let best = Infinity;
    let shift = 0;
    for (let k = 0; k < POINTS; k += 2) {
      let d = 0;
      for (let i = 0; i < POINTS; i += 4) d += Math.hypot(start[(i + k) % POINTS][0] - b[i][0], start[(i + k) % POINTS][1] - b[i][1]);
      if (d < best) [best, shift] = [d, k];
    }
    start = start.map((_, i) => start[(i + shift) % POINTS]);
  }
  const ghost = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  for (const p of ['fill', 'stroke', 'stroke-width', 'stroke-linecap', 'stroke-linejoin', 'fill-opacity', 'stroke-opacity', 'mix-blend-mode']) ghost.style.setProperty(p, s.cs.getPropertyValue(p));
  // Beside the shape, so that it keeps its depth in the drawing; at the end where the drawing counts its children.
  const svg = s.el.ownerSVGElement;
  if (to.counts) svg.append(ghost);
  else s.el.before(ghost);
  const plain = /^rgb/.test(o.paint) && /^rgb/.test(s.paint);
  if (plain && o.paint !== s.paint) ghost.animate([{ [s.filled ? 'fill' : 'stroke']: o.paint }, {}], { duration: ms, easing: EASE });
  o.el.animate([{}, { opacity: 0 }], { duration: ms * (plain ? 0.16 : 0.45), easing: 'linear', fill: 'forwards' });
  const g = { ghost, el: s.el, a: start, b: s.outline, closed: s.filled, t0: tick(), ms, from: o.o, base: +s.cs.opacity, rise: plain ? 0.12 : 0.4, now: start, moving: to.root.getAnimations({ subtree: true }).some((a) => a.effect?.target.contains(s.el)) };
  ghosts.push(g);
  hide(s.el);
  aim(g);
  stepGhost(g);
}

/** Reads where the real shape is right now: it may be moving by itself. */
function aim(g) {
  g.to = g.el.isConnected ? g.el.getScreenCTM() : null;
  g.host = g.to && g.ghost.parentNode.getScreenCTM();
  if (g.host && !(g.host.a * g.host.d - g.host.b * g.host.c)) g.host = null; // its drawing is folded up to nothing
}

function stepGhost(g) {
  const p = clamp((tick() - g.t0) / g.ms, 0, 1);
  if (p >= 1 || !g.to || !g.host) {
    g.ghost.remove();
    show(g.el);
    g.el.style.removeProperty('opacity');
    return false;
  }
  const e = p < 0.5 ? 4 * p * p * p : 1 - (-2 * p + 2) ** 3 / 2;
  const b = placed(g.b, g.to);
  g.now = g.a.map((q, i) => [lerp(q[0], b[i][0], e), lerp(q[1], b[i][1], e)]);
  const h = g.host;
  const det = h.a * h.d - h.b * h.c;
  const pts = g.now.map(([x, y]) => [(h.d * (x - h.e) - h.c * (y - h.f)) / det, (h.a * (y - h.f) - h.b * (x - h.e)) / det]);
  const n = pts.length;
  const at = (i) => `${pts[i][0].toFixed(2)} ${pts[i][1].toFixed(2)}`;
  let d = `M ${at(0)}`;
  for (let i = 1; i < n; i++) d += `L${at(i)}`;
  g.ghost.setAttribute('d', g.closed ? `${d}Z` : d);
  // The sampled outline takes over from the exact one and hands over to the next while both lie on each other.
  const over = clamp((p - 0.82) / 0.18, 0, 1);
  g.ghost.style.opacity = String(lerp(g.from, g.base, e) * clamp(p / g.rise, 0, 1) * (1 - over * over));
  if (over > 0) {
    show(g.el);
    g.el.style.opacity = String(g.base * Math.min(1, over * 1.5));
  }
  return true;
}

// ------------------------------------------------------------------ one screen becomes the next

let moment = 0;
/** Later, unless the screen has moved on to another moment by then. */
function later(fn, ms) {
  const at = moment;
  setTimeout(() => at === moment && fn(), ms);
}

/** What is on screen becomes the past of the next moment; it stays until the new moment has grown out of it. */
function carry() {
  moment++;
  syncCredits();
  sceneStart = wall();
  account();
  if (media.audio) fadeOut(media.audio);
  media.audio = media.data = null;
  controls();
  base.dancer.forget();
  setPerforming(false);
  const past = [...cues.values()];
  cues.clear();
  for (const c of past) {
    c.stale = true;
    c.until = c.lasts = null;
    cues.set(`~${++serial}`, c);
  }
  while (queue.length) drop(0);
  applied.clear();
  streams.clear();
  acts.length = 0;
  tinted = -TINT;
  patterns = {};
  base.wardrobe.bare();
  lesson?.put(lesson.step);
  lesson = null;
  got = {};
  scene = null;
  letters?.clear();
  spelled.clear();
  leaveSpace();
  without([]);
  for (const id of [...pending.keys()]) arrived(id);
  handsUp = false;
  ownPlace = base.moved = null;
  for (const [id, v] of velodies) if (id !== 'velody') v.leave(wall());
  base.home = false;
  lastBeat = lastSection = -1;
  melt();
  for (const b of dock.children) {
    b.classList.replace('on', 'gone');
    setTimeout(() => b.remove(), 520);
  }
}

function fadeOut(a) {
  const v = a.volume;
  const t0 = performance.now();
  const step = () => {
    a.volume = Math.max(0, v * (1 - (performance.now() - t0) / 700));
    if (a.volume > 0) setTimeout(step, 40);
    else a.pause();
  };
  step();
}

/** Whatever the new moment did not use dissolves, and a Velody nobody has placed steps aside. */
function settle() {
  if (cueMood === 'think') mood('calm');
  const waits = queue.some(unpainted); // then the old world stays behind until the picture of the next one is there
  for (const c of cues.values()) if (c.stale && !(waits && c.layer === 'back')) letGo(c, new Set(), MORPH, 0.05);
  if (!base.home && cues.size) {
    if (taken().some((b) => inTheWay(b, base.target))) giveWay();
    base.home = true;
  }
}

const NIGHT = 'radial-gradient(120% 90% at 50% 40%, #0d1020 0%, #05060a 70%)';
/** A song has the screen for itself. Its stream ends only with it, so it is now that everything goes that an answer or her own world has left, also what she wears of it. */
function yieldAll() {
  undress();
  setSky(NIGHT);
  for (const c of cues.values()) if (c.stale) letGo(c, new Set(), MORPH, 0);
}

/** Back to just Velody, by the same continuous movement. */
function rest() {
  carry();
  setSky(NIGHT);
  setPalette(['#9fe8ff', '#b8a6ff', '#ff9ec7', '#ffe08a', '#ffffff'], '#f3f5ff');
  base.placeExpr = null;
  base.setProps([]);
  propsListener = null;
  mood('calm');
  base.setPalette(['#9fe8ff', '#b8a6ff', '#ff9ec7']);
  base.place(...middle());
  for (const c of cues.values()) letGo(c, new Set(), MORPH, 0.05);
}

const sky = byId('sky');
function setSky(background) {
  const d = document.createElement('div');
  d.style.background = background;
  sky.append(d);
  d.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 1400, easing: 'ease-in-out' }).finished.then(() => {
    while (sky.contains(d) && sky.firstChild !== d) sky.firstChild.remove();
  }, () => {});
}

const paint = { colors: ['#9fe8ff', '#b8a6ff', '#ff9ec7', '#ffe08a', '#ffffff'], ink: '#f3f5ff', ground: '#0a0c16' };
/** Relative luminance of a hex colour, 0 to 1. */
function brightness(color) {
  const h = color.slice(1);
  const parts = h.length < 6 ? [...h].slice(0, 3).map((c) => c + c) : h.match(/../g).slice(0, 3);
  const [r, g, b] = parts.map((c) => (parseInt(c, 16) / 255) ** 2.2);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
const rgb = (hex) => {
  const h = hex.slice(1);
  return (h.length < 6 ? [...h].slice(0, 3).map((c) => c + c) : h.match(/../g).slice(0, 3)).map((c) => parseInt(c, 16) / 255);
};
const look = () => ({ ink: rgb(paint.ink), ground: rgb(paint.ground), colors: paint.colors.map(rgb) }); // the same for the letters
function setPalette(colors, ink) {
  colors.slice(0, 5).forEach((c, i) => document.body.style.setProperty(`--c${i + 1}`, (paint.colors[i] = c)));
  if (ink && ink !== paint.ink) {
    paint.ink = ink;
    document.body.style.setProperty('--ink', ink);
    document.body.style.setProperty('--ground', (paint.ground = brightness(ink) > 0.2 ? '#0a0c16' : '#ffffff'));
    byId('hud').style.color = ink;
    tell({ type: 'ink', color: ink });
  }
  solids?.light(paint.colors, paint.ink);
  letters?.light(look());
}

const oldScenes = new Set();
function applyScene(el) {
  undress();
  const colors = (el.getAttribute('palette') || '').split(/[\s,]+/).filter((c) => /^#[0-9a-f]{3,8}$/i.test(c));
  const ink = el.getAttribute('ink');
  setPalette(colors, /^#[0-9a-f]{3,8}$/i.test(ink ?? '') ? ink : null);
  const bg = el.getAttribute('bg');
  if (bg && !loads(bg)) {
    setSky(bg);
    // The old world melts into the new light, unless its successor is here already and will be made out of it.
    const heir = queue.some((q) => q.op === 'add' && q.el.getAttribute('layer') === 'back' && due(q) <= 0);
    if (!heir) for (const c of cues.values()) if (c.stale && c.box.full && c.leaving == null) {
      c.leaving = wall();
      c.out = 1.3;
      c.fade = c.root.animate([{}, { opacity: 0 }], { duration: 1300, easing: 'ease-in-out', fill: 'forwards' });
    }
  }
  // The old picture recedes behind the new light until it is used or let go.
  for (const c of cues.values()) if (c.stale && c.leaving == null && !c.speaks) c.root.animate([{}, { opacity: 0.55 }], { duration: 900, easing: 'ease-out', fill: 'forwards' });
  const styles = [...el.querySelectorAll('style')];
  const css = styles.map((s) => s.textContent).join('\n');
  for (const s of styles) s.remove();
  if (css.trim()) {
    // Cues are styled by the scene they were born under, for as long as they live.
    const cls = `s${++scopes}`;
    scene = null;
    const { sheet, own: keyframes } = confine(css, `${cls}_`, (s) => {
      if (ROOT.test(s)) return s.replace(ROOT, '#stage');
      const [, subject, pseudo] = /^(.*?)(::[\w-]+.*)?$/s.exec(s);
      return `${subject}:where(.${cls}, .${cls} *)${pseudo ?? ''}`;
    });
    for (const o of oldScenes) if (!document.querySelector(`.${o.cls}`)) {
      disown(o.sheet);
      oldScenes.delete(o);
    }
    scene = { cls, keyframes, css, sheet: adopt(sheet) };
    oldScenes.add(scene);
    sceneListener = new Listener(stageEl, css);
  }
  if (!el.children.length) return null;
  const art = el.ownerDocument.createElement('cue'); // what else a scene holds is its background; in the live document it would load before it is judged
  for (const [k, v] of [['id', '__scene_art'], ['layer', 'back'], ['place', 'full']]) art.setAttribute(k, v);
  art.append(...el.childNodes);
  return art;
}

let cueMood = 'calm';
function mood(m) {
  base.mood = cueMood = m;
}

let wornIn = 0;
/** A costume belongs to its answer: she takes it off when the next one begins. */
function undress() {
  if (wornIn === moment) return;
  wornIn = moment;
  propsListener = null;
  base.setProps([]);
}

function applyVelody(el, stream, xml) {
  const parentId = el.getAttribute('parent');
  if (parentId && media.data) return;
  const childId = `${stream}/${el.getAttribute('id')}`;
  const id = parentId || velodies.has(childId) ? childId : 'velody';
  let v = velodies.get(id);
  if (v?.xml === xml && (v !== base || base.home)) return;
  const colors = (el.getAttribute('palette') || '').split(/[\s,]+/).filter((c) => /^#[0-9a-f]{6}$/i.test(c));
  if (!v) {
    const parent = velodies.get(parentId === 'velody' ? 'velody' : `${stream}/${parentId}`) || base;
    v = new Velody(velodySvg, id, { palette: colors.length ? colors : undefined, parent });
    velodies.set(id, v);
    v.bud(wall());
  } else if (colors.length) v.setPalette(colors);
  v.xml = xml;
  const m = el.getAttribute('mood');
  if (v === base) {
    base.home = true;
    mood(VELODY_MOODS.includes(m) ? m : cueMood === 'focus' || cueMood === 'think' ? 'calm' : cueMood);
  } else if (VELODY_MOODS.includes(m)) v.mood = m;
  const [feel, gesture] = [el.getAttribute('feel') ?? '', el.getAttribute('gesture') ?? ''];
  const felt = `${stream} ${feel} ${gesture}`;
  if ((feel || gesture) && v.told !== felt) { // the same cue comes again when she only gets another place
    v.told = felt;
    v.mean(readFeel(feel), gesture.trim().toLowerCase());
  }
  const shape = parseFloat(el.getAttribute('shape'));
  if (Number.isFinite(shape)) v.shape = clamp(shape, 0, 1);
  const place = el.getAttribute('place');
  if (place) {
    v.placeExpr = place;
    if (v === base) ownPlace = null;
    seat(v);
    if (v === base && covers(allMarks(), base.target)) giveWay();
  }
  if (!el.children.length) return v === base && undress();
  wornIn = moment;
  const cls = `q${++scopes}`; // what she wears is styled for her alone
  const inert = document.implementation.createHTMLDocument('');
  const worn = inert.createElementNS('http://www.w3.org/2000/svg', 'svg');
  worn.innerHTML = el.innerHTML.replace(/<\/?svg[^>]*>/g, '');
  const sheet = localise(worn, cls, el.getAttribute('id'));
  const holder = document.createElementNS('http://www.w3.org/2000/svg', 'g');
  holder.setAttribute('class', `${cls} is-in`);
  if (sheet) holder.append(Object.assign(document.createElementNS('http://www.w3.org/2000/svg', 'style'), { textContent: [...sheet.cssRules].map((r) => r.cssText).join('\n') }));
  holder.append(...worn.childNodes);
  if (v === base) propsListener = new Listener(holder, xml);
  v.setProps([holder]);
}

function seat(v) {
  if (v.moved && v.moved === v.placeExpr) return; // she has made room there already
  v.moved = null;
  const { x, y, r } = given(v.placeExpr);
  v.place(x, y, r);
}
/** Where and how large a place makes a Velody. */
function given(place) {
  if (place === 'home') {
    const [x, y, r] = middle();
    return { x, y, r };
  }
  const b = box(place, 'info');
  const scale = place.startsWith('perch ') ? 0.15 : 0.31;
  return { x: b.x + b.w / 2, y: b.y + b.h / 2, r: Math.min(b.w, b.h) * scale };
}

const area = (r) => r.width * r.height;
/** The thing left from the previous moment that a new cue grows out of. */
function claim(c) {
  const past = [...cues.values()].filter((o) => o.stale && o.leaving == null);
  const own = past.find((o) => o.id === c.id) ?? past.find((o) => shares(o, c));
  if (own) return own;
  let best = null;
  const r = c.root.getBoundingClientRect();
  for (const o of past) {
    if (o.isArt !== c.isArt || (o.layer === 'back') !== (c.layer === 'back')) continue;
    const d = apart(o.root.getBoundingClientRect(), r);
    if (!best || d < best.d) best = { o, d };
  }
  return best?.o ?? null;
}

/** What gives way when a cue comes to its place: old text to new text, and old matter to whatever takes its room. */
function givesWay(c) {
  const r = c.root.getBoundingClientRect();
  return [...cues.values()].filter((o) => {
    if (o.leaving != null || o === c) return false;
    if (!o.stale) return c.speaks && o.speaks && o.rest() > 0 && o.rest() < 0.6 && meets(r, o.root.getBoundingClientRect()); // its time is up anyway
    if ((c.speaks && o.speaks) || shares(o, c)) return true;
    if (c.box.full || o.box.full) return false;
    const q = o.root.getBoundingClientRect();
    const x = Math.min(r.right, q.right) - Math.max(r.left, q.left);
    const y = Math.min(r.bottom, q.bottom) - Math.max(r.top, q.top);
    return x > 0 && y > 0 && x * y > 0.2 * Math.min(area(r), area(q));
  });
}

function put(c) {
  show(c.root);
  c.shown = wall();
  const before = cues.get(c.key) ?? claim(c);
  if (before) {
    for (const [k, o] of cues) if (o === before) cues.delete(k);
    cues.set(`~${++serial}`, before); // lives on until it has become the new one or has left; out of this list it would never be taken away
  }
  const past = givesWay(c).filter((o) => o !== before);
  cues.set(c.key, c);
  transform(before?.leaving == null ? before : null, past, c);
  grounded = 0;
}

const parse = (xml) => {
  const t = document.createElement('template');
  t.innerHTML = xml;
  return t.content.querySelector('cue');
};

/** The same cue somewhere else or in another size. If its content only moves and grows as a whole it stays the same
 *  object; if its lines break differently, the old setting becomes the new one like any other cue. */
function reshape(c) {
  if (c.leaving != null) return;
  const was = [c.root.style.cssText, c.body.style.cssText];
  const memo = new Map();
  const marks = () => {
    if (c.isArt) {
      const m = c.body.firstElementChild.getScreenCTM?.();
      return m ? [[m.e, m.f], [m.a * 100 + m.c * 100 + m.e, m.b * 100 + m.d * 100 + m.f]] : [];
    }
    return c.words.flatMap((w) => {
      const r = w.getBoundingClientRect();
      return [[r.left, r.top], [r.right, r.bottom]];
    });
  };
  const figure = c.isArt && c.body.firstElementChild.dataset.material ? c.body.firstElementChild : null;
  const old = figure ? thingState(figure, memo) : marks();
  const calm = finite(c.root).every((a) => a.id === 'place');
  c.root.style.transform = c.root.style.transformOrigin = '';
  c.root.getAnimations().filter((a) => a.id === 'place').forEach((a) => a.cancel());
  c.layout();
  if (figure) return travel(old, thingState(figure, new Map()), MORPH);
  const next = marks();
  const mean = (p) => [p.reduce((s, q) => s + q[0], 0) / p.length, p.reduce((s, q) => s + q[1], 0) / p.length];
  const spread = (p, m) => Math.sqrt(p.reduce((s, q) => s + (q[0] - m[0]) ** 2 + (q[1] - m[1]) ** 2, 0)) || 1;
  if (calm && next.length) {
    const [a, b] = [mean(old), mean(next)];
    let k = spread(old, a) / spread(next, b);
    const rigid = next.every((q, i) => Math.hypot(a[0] + (q[0] - b[0]) * k - old[i][0], a[1] + (q[1] - b[1]) * k - old[i][1]) < 3);
    if (rigid) {
      const [cx, cy] = centre(c.root.getBoundingClientRect());
      let [x, y] = [a[0] + (cx - b[0]) * k - cx, a[1] + (cy - b[1]) * k - cy];
      if (c.box.full) [k, x, y] = [Math.max(1, k), 0, 0]; // a world always fills the screen
      c.root.animate([{ translate: `${x.toFixed(2)}px ${y.toFixed(2)}px`, scale: k.toFixed(4) }, {}], { id: 'place', duration: MORPH, easing: EASE });
      return;
    }
  }
  // Not one movement: set it anew and let the old become the new.
  [c.root.style.cssText, c.body.style.cssText] = was;
  put(rendition(c));
}

/** The same cue once more, with other attributes and perhaps other content. */
function rendition(c, change) {
  const el = parse(c.xml);
  el.setAttribute('place', c.place);
  el.setAttribute('align', c.align.join(' '));
  if (c.until) el.setAttribute('until', c.until);
  if (change) {
    for (const a of change.attributes) if (a.name !== 'op') el.setAttribute(a.name, a.value);
    if (change.childNodes.length) el.replaceChildren(...change.childNodes);
  }
  const n = new Cue(c.key, c.stream, el, el.outerHTML);
  n.born = c.born;
  n.stale = c.stale;
  return n;
}

function apply(item, key) {
  const { el, stream, xml, op, id } = item;
  if (op === 'next') return showAsk(el.getAttribute('key'), el.getAttribute('ask'));
  if (op === 'hand' && id === 'velody') { // the place she is going to have: free of everything else
    ownPlace = el.getAttribute('place');
    if (base.home || taken().some((b) => inTheWay(b, base.target))) giveWay();
    return;
  }
  if (op === 'hand') return announce(id, el.getAttribute('place') || 'full');
  if (op === 'scene') {
    const art = applyScene(el);
    if (art) receiveCue('__scene', art.outerHTML);
    return;
  }
  if (op === 'dance') return base.dancer.ask(el.getAttribute('moves'), now());
  if (op === 'velody') {
    applyVelody(el, stream, xml);
    return;
  }
  const c = cues.get(key);
  if (op === 'remove') {
    if (id !== 'velody') velodies.get(key)?.leave(wall());
    if (!item.at || left(item.at, stream) != null) c?.leave(); // a moment nobody can tell takes nothing away
    arrived(id);
    return;
  }
  if (op !== 'patch' && op !== 'add') return;
  if (op === 'patch') {
    if (!c) return;
    if (el.childNodes.length) put(rendition(c, el));
    else {
      c.read(el);
      reshape(c);
    }
    return;
  }
  const there = alike(item, key);
  if (there) item.set?.gone(); // set for nothing
  if (there && there.xml !== xml) there.slide(el, xml);
  else if (there?.stale) { // it means the same in this moment too
    for (const [k, o] of cues) if (o === there) cues.delete(k);
    cues.set(key, Object.assign(there, { key, stream, stale: false }));
    there.root.animate([{}, { opacity: 1 }], { duration: 700, fill: 'forwards' });
  } else if (!there) {
    const n = item.set;
    n.born = wall();
    put(n);
    if (n.until && !ofSong(n.until) && n.rest() < READ) { // written for an earlier moment: it still gets its time
      const span = n.rest() - due(item);
      n.lasts = wall() + Math.max(READ, Number.isFinite(span) ? span : 0);
    }
    if (n.lyric != null && !n.until && media.data?.lyrics?.[n.lyric + 1]) {
      n.until = `line:${n.lyric + 1}-0.36s`; // a line lives until the next one unless the stream says otherwise
      n.out = Math.min(n.out, 0.28);
    }
    base.look(...centre(n.root.getBoundingClientRect()));
  }
  arrived(id);
  if (cueMood === 'think') mood('calm');
}

// ------------------------------------------------------------------ parts that are still being drawn

// Light gathers where something is about to be, and Velody goes from one such place to the next as if she were drawing it.
const pending = new Map(); // id -> { place, light }
let handsUp = false;
let visitAt = 0;

/** Places that are taken or about to be: what is on screen, what waits to be performed, what other hands are drawing. */
function taken() {
  const list = [...cues.values()].filter((c) => !c.stale && c.leaving == null).map((c) => c.box);
  for (const q of queue) if (q.room) list.push(q.room);
  for (const h of pending.values()) if (h.place !== 'full') list.push(box(h.place, 'info'));
  return list.filter((b) => b.w * b.h < 0.7 * V.safe.w * V.safe.h);
}
/** From a point to a box; negative inside it. */
const gap = (x, y, b) => {
  const [dx, dy] = [Math.max(b.x - x, x - b.x - b.w), Math.max(b.y - y, y - b.y - b.h)];
  return dx < 0 && dy < 0 ? Math.max(dx, dy) : Math.hypot(Math.max(dx, 0), Math.max(dy, 0));
};
const inTheWay = (b, { x, y, r }, room = 1.08) => gap(x, y, b) < r * room;

/** Where the words, photos and things of a cue really are. A picture that is the world itself is not in anybody's way. */
function marks(c) {
  const things = c.layer === 'back' ? [] : materials(c.body);
  return [...c.words, ...drawnWords(c), ...things].map((el) => {
    const r = el.getBoundingClientRect();
    return { el, x: r.left, y: r.top, w: r.width, h: r.height };
  }).filter((m) => m.w > 1 && m.h > 1 && m.w * m.h < 0.6 * V.w * V.h);
}
/** Of the moment before, too: as long as it stands there, somebody reads it. */
const allMarks = () => [...[...cues.values()].filter((c) => c.leaving == null && !c.enterAt).flatMap(marks), ...caption()];
/** The boss's own words over an answer, as far as they reach. */
function caption() {
  const el = heardEl.classList.contains('alone') ? null : heardEl.querySelector('p');
  if (!el) return [];
  const line = document.createRange();
  line.selectNodeContents(el);
  const r = line.getBoundingClientRect();
  return [{ el, x: r.left, y: r.top, w: r.width, h: r.height }];
}
/** What waits to be performed and is measured already. */
const ahead = () => queue.flatMap((q) => q.marks ?? []).concat(letters ? letters.type.words(now(), FORESIGHT).map((w) => ({ x: w.x, y: w.y, w: w.w, h: w.h, coming: true })) : []);
/** Whether she stands on something that is to be read or seen; what is only a breath of ink does not count. */
const covers = (list, spot) => list.some((m) => inTheWay(m, spot, 0.92) && (m.coming || (m.el.checkVisibility() && stance(m.el, new Map()).o > 0.3)));

/** Velody makes room: she stays in the place she was given if there is a free spot in it, smaller if she must, and
 *  otherwise goes to the freest spot on the screen. */
function giveWay() {
  visitAt = wall() + 1.4;
  gaveWay = wall();
  const waiting = queue.filter((q) => q.room && !q.marks).map((q) => q.room);
  const hands = [...pending.values()].filter((h) => h.place !== 'full').map((h) => box(h.place, 'info'));
  const rooms = [...ahead(), ...allMarks(), ...waiting, ...hands].filter((b) => b.w * b.h < 0.7 * V.safe.w * V.safe.h);
  const search = (area, r, from) => {
    let best = null;
    const [w, h] = [Math.max(0, area.w - r * 2.2), Math.max(0, area.h - r * 2.2)];
    for (let i = 0; i <= 12; i++) for (let j = 0; j <= 16; j++) {
      const x = area.x + (area.w - w) / 2 + (w * i) / 12;
      const y = area.y + (area.h - h) / 2 + (h * j) / 16;
      const free = Math.min(r * 2.2, ...rooms.map((b) => gap(x, y, b)));
      const score = free - Math.hypot(x - from.x, y - from.y) * 0.06;
      if (!best || score > best.score) best = { x, y, r, free, score };
    }
    return best;
  };
  const expr = ownPlace ?? base.placeExpr;
  if (expr) {
    base.placeExpr = expr;
    const own = box(expr, 'info');
    const from = given(expr);
    base.moved = null;
    if (!rooms.some((b) => inTheWay(b, from))) return seat(base);
    base.moved = expr;
    for (const k of [1, 0.8, 0.64, 0.5]) {
      const spot = from.r * k >= 20 ? search(own, from.r * k, from) : null;
      if (spot && spot.free > spot.r * 1.08) return base.place(spot.x, spot.y, spot.r);
    }
  }
  const { x, y } = base.target;
  const spot = search(V.safe, clamp(Math.min(V.w, V.h) * 0.06, 24, 38), base.pos);
  if (spot.free > Math.min(...rooms.map((b) => gap(x, y, b))) + 4) base.place(spot.x, spot.y, spot.r);
  else base.place(x, y, spot.r); // nowhere is better than here
}

let ownPlace = null; // announced for her, before she is drawn there
let gaveWay = 0;
let watched = 0;
const FORESIGHT = 1.4; // s
const nameOf = (q) => `${q.stream}/${q.id}`;
/** What a song brings is set out of sight before its time, one thing after another, so that nothing but its appearance is
 *  left to do on the beat; and as a sung line cannot wait for her, she is out of its way when it comes. */
function foresee() {
  if (queue.some((q) => q.set && due(q) < 0.08)) return; // that frame has enough to do
  const next = queue.find((q) => q.op === 'add' && q.ready && !q.marks && ofSong(q.at) && due(q) < FORESIGHT);
  if (!next) return;
  const when = due(next);
  if (!next.set && when > 0.3 && !alike(next, nameOf(next)) && !queue.some((q) => q !== next && (q.op === 'scene' || nameOf(q) === nameOf(next)) && due(q) <= when)) {
    next.set = new Cue(nameOf(next), next.stream, next.el, next.xml);
    return;
  }
  if (next.set) { // where its words will be is measured in a frame of its own
    const c = next.set;
    if (when > 0.3 && c.speaks) { // as large and as far as singing makes it
      c.root.classList.add('is-in', 'is-now');
      for (const u of c.units) u.classList.add('on');
      for (const x of finite(c.root)) x.finish();
    }
    next.marks = marks(c).map((m) => ({ ...m, coming: true }));
    c.root.classList.remove('is-in', 'is-now');
    for (const u of c.units) u.classList.remove('on');
    for (const s of c.sung ?? []) if (s.on) s.u.classList.add('on'); // sung already, in a line that comes late
    return;
  }
  const trial = new Cue(`${next.stream}/${next.id}`, next.stream, next.el.cloneNode(true), next.xml);
  trial.root.classList.add('is-in', 'is-now'); // as large and as far as singing makes it
  for (const u of trial.units) u.classList.add('on');
  for (const x of finite(trial.root)) x.finish();
  next.marks = marks(trial).map((m) => ({ ...m, coming: true }));
  trial.gone();
}

/** Words may wander, wrap differently, grow or go: she keeps an eye on them, and on the place she was given. */
function mindWords() {
  if (inSpace) return; // there she has places of her own
  if (wall() - watched < 0.25) return;
  watched = wall();
  foresee();
  if (base.parent) return;
  const here = allMarks();
  noteThings(here);
  const list = [...here, ...ahead()];
  // Out of the way at once, back without haste.
  if (covers(list, base.target) || (wall() - gaveWay > 0.8 && base.moved && base.moved === base.placeExpr && !covers(list, given(base.moved)))) giveWay();
}

let grounded = 0;
/** Often while the screen is changing, now and then while its worlds only drift. */
let looking = false;
/** A look at the ground holds a phone up for several frames: not during a song, and not when frames are late already. */
const blind = () => !!media.data || pace.step >= MIDDLE;
function mindInk() {
  if (!cues.size || looking || blind() || wall() < grounded) return;
  looking = true;
  grounded = Infinity;
  const here = [...cues.values()].filter((c) => c.leaving == null && !c.enterAt);
  const changing = here.some((c) => wall() - c.shown < 4);
  const fresh = new Set(); // just arriving: they come with the ground they need
  const words = here.flatMap((c) => [...c.words, ...drawnWords(c)].filter((w) => c.root.contains(w) && (wall() - c.shown < 0.6 ? fresh.add(w) : stance(w, new Map()).o > 0.3)));
  mindGround(stageEl, words, V.w, V.h, fresh).catch((e) => console.warn('ground', e)).then(() => {
    looking = false;
    grounded = Math.min(grounded, wall() + (changing ? 0.5 : 2.5));
  });
}

function announce(id, place) {
  if (pending.has(id)) return;
  handsUp = true;
  let light = null;
  if (place !== 'full') {
    light = document.createElement('div');
    light.className = 'v-seed';
    light.append(document.createElement('i'), document.createElement('i'), document.createElement('i'));
    light.style.setProperty('--n', String(pending.size));
    layerEl.back.append(light);
  }
  const hand = { place, light };
  pending.set(id, hand);
  seatLight(hand);
}
function seatLight({ place, light }) {
  if (!light) return;
  const b = box(place, 'info');
  Object.assign(light.style, { left: `${b.x}px`, top: `${b.y}px`, width: `${b.w}px`, height: `${b.h}px` });
}

function arrived(id) {
  const hand = pending.get(id);
  if (!hand) return;
  pending.delete(id);
  hand.light?.animate([{}, { opacity: 0 }], { duration: 1100, easing: 'ease-in-out', fill: 'forwards' }).finished.then(() => hand.light.remove(), () => {});
  if (handsUp && !pending.size) later(settle, 300);
}

function visit() {
  if (!pending.size || base.home || wall() < visitAt) return;
  const next = [...pending].find(([id, h]) => h.place !== 'full' && !queue.some((q) => q.id === id));
  if (!next) return;
  const [id, hand] = next;
  pending.delete(id);
  pending.set(id, hand);
  const b = box(hand.place, 'info');
  visitAt = wall() + 1.7;
  const spot = { x: b.x + b.w * (0.3 + Math.random() * 0.4), y: b.y + b.h * (0.3 + Math.random() * 0.4), r: clamp(Math.min(b.w, b.h) * 0.2, 24, 58) };
  if (covers(allMarks(), spot)) return;
  base.place(spot.x, spot.y, spot.r);
  mood('focus');
}

// ------------------------------------------------------------------ the queue

/** Entry point for one cue from any transport. A cue sent again replaces the one still waiting under its name. */
function receiveCue(stream, xml) {
  const el = parse(xml);
  if (!el) return;
  const op = el.getAttribute('op') || 'add';
  if (op === 'dance') el.id = 'dance';
  if (op === 'velody' && !el.id) el.id = el.hasAttribute('parent') ? 'child' : 'velody';
  const { id } = el;
  if (!id) return;
  if (transport && stream === 'song' && id === 'title') return;
  if (op === 'act' || op === 'acts' || op === 'piece') return cast(el, op, id, stream);
  const at = el.getAttribute('at');
  if (op === 'add' && expired({ el, stream })) return; // drawn too late: nobody needs its pictures any more
  if (op === 'add' && el.getAttribute('layer') === 'letters') {
    if (el.hasAttribute('line') && take?.able) return take.verse(parseInt(el.getAttribute('line'), 10), readSpelling(el), id.endsWith('-ko')); // it stands in the space of its song
    if (!spell(stream, el)) plainly(el);
  }
  if (el.getAttribute('layer') === 'letters') return;
  const [, line, korean] = /^l(\d+)(-ko)?$/.exec(op === 'remove' && stream === 'song' ? id : '') ?? [];
  if (line && take?.able) return take.verse(+line, { words: [] }, !!korean);
  const spelt = op === 'patch' && spelled.get(`${stream}/${id}`);
  if (spelt) { // the same word somewhere else
    if (el.hasAttribute('place')) spelt[1].setAttribute('place', el.getAttribute('place'));
    spell(...spelt);
    return;
  }
  if (op === 'add' || op === 'remove') unspell(`${stream}/${id}`);
  const item = { el, stream, xml, id, op, at, came: wall(), ready: op !== 'add' && op !== 'patch' && op !== 'scene' };
  const ready = () => (item.ready = true);
  if (!item.ready) prepare(el).then(ready, ready);
  const shown = materials(el).map((f) => picture(f.dataset.material).ready);
  item.painted = !shown.length || el.getAttribute('layer') !== 'back';
  if (!item.painted) Promise.all(shown).then(() => (item.painted = true));
  const layer = el.getAttribute('layer') || 'info';
  if (op === 'add' && !ofSong(at) && (layer !== 'back' && el.getAttribute('place'))) item.room = box(el.getAttribute('place'), layer);
  const i = op === 'patch' ? -1 : queue.findIndex((q) => q.id === id && q.stream === stream && q.op === op && q.at === at);
  if (i >= 0) {
    queue[i].set?.gone();
    queue[i] = item;
  } else queue.push(item);
  if (item.room && !base.home && item.room.w * item.room.h < 0.7 * V.safe.w * V.safe.h && (inTheWay(item.room, base.target) || inTheWay(item.room, base.pos))) giveWay();
}
// ---- words that are bodies

const roomOfLetters = () => ({ w: V.w, h: V.h, floor: V.h, get safe() { return V.safe; }, dpr: devicePixelRatio }); // the safe part is read when a line is placed: it is the one of now, under the pills or not
let letters = null; // see letters.js; null while there is nothing to draw them with
let take = null; // the space of a song, see take.js

const spelled = new Map(); // name -> [stream, cue], to be timed again when the song is measured better

/** A cue of the letters. False when they cannot be drawn on this phone. */
function spell(stream, el) {
  const name = `${stream}/${el.id}`;
  if (!letters?.able) return false;
  const start = () => {
    const wait = left(el.getAttribute('at') || 'now', stream) ?? 0;
    return now() + (Number.isFinite(wait) ? Math.max(0, wait) : 0);
  };
  const end = () => (el.hasAttribute('until') ? now() + (left(el.getAttribute('until'), stream) ?? 6) : Infinity);
  const n = parseInt(el.getAttribute('line'), 10);
  const from = start(); // on the clock of the moment, whenever it is asked again
  const cue = readSpelling(el);
  const texts = cue.words.map((w) => w.text);
  const line = media.data?.lyrics?.[n];
  if (!texts.length || (!Number.isNaN(n) && !line)) return true; // nothing to say, or a line that this song does not have
  if (!letters.line(name, cue, line ? sungAt(line, media.data.lyrics[n + 1], texts, end()) : shownAt(from, texts, end()))) return false;
  spelled.set(name, [stream, el]);
  const i = queue.findIndex((q) => nameOf(q) === name && q.op === 'add'); // it stood there as plain text until now
  if (i >= 0) drop(i);
  cues.get(name)?.leave();
  return true;
}
function unspell(name) {
  if (spelled.delete(name)) letters?.drop(name);
}

// ---- the space of a song

let parcel = null; // the package of a group, which comes in pieces ahead of its song: { mark, pieces }
/** One piece of it. After a break in the line they all come again: the song on the stage has its group already. */
function collect(piece) {
  const { mark, n, of, text } = piece ?? {};
  if (media.data?.troupe === mark) return;
  if (typeof mark !== 'string' || !mark || !Number.isInteger(of) || of < 1 || of > 384 || !Number.isInteger(n) || n < 0 || n >= of || typeof text !== 'string' || text.length > 1 << 19) {
    parcel = null;
    return;
  }
  if (parcel?.mark !== mark) parcel = { mark, pieces: Array(of).fill(null) };
  if (parcel.pieces.length !== of || (parcel.pieces[n] !== null && parcel.pieces[n] !== text)) parcel = null;
  else parcel.pieces[n] = text;
}
/** The song gets the group that it names, if all of it is there. Otherwise she dances alone, until its end. */
function gather(music) {
  const offered = parcel;
  parcel = null;
  if (!music.troupe || offered?.mark !== music.troupe || offered.pieces.includes(null)) return;
  try {
    music.ensemble = JSON.parse(offered.pieces.join(''));
  } catch (error) {
    console.warn('ensemble: unreadable package', error.message);
  }
}

/** What is known of the song goes to its take. */
function enterSpace() {
  if (!take?.able) return;
  take.play(media.data);
  if (!take.score) delete media.data.ensemble; // it cannot be danced here, and is not read again with every better measurement
  if (!inSpace) { // until its first scene stands she waits for it in the middle
    base.placeExpr = null;
    base.place(...middle());
  }
  settleIn();
}
let surroundings = null; // the description of the space, as the server has sent it last
let ownThings = {}; // the songs' own things that have been made into 3D, as the server has sent them last
/** What the space is like, and its colours for whatever the page itself writes over it. */
function settleIn() {
  if (!surroundings || surroundings.id !== media.data?.id) return;
  take?.learn(surroundings);
  take?.models.know(ownThings);
  without(surroundings.away ?? []);
  setPalette(surroundings.palette, surroundings.ink);
  base.setPalette(surroundings.palette.slice(1, 4));
}
/** What he wants off the screen while this song plays, where it does not stand in the space: `take` leaves it out by itself. */
function without(away) {
  for (const what of ['velody', 'letters']) stageEl.classList.toggle(`v-no-${what}`, away.includes(what));
}
let inSpace = false;
let asks = false; // he is wanted to sing, and the app knows it
let fading = null;
/** She goes in when the first scene stands and not before: until then the space is empty and unseen. What was last painted of her on the stage fades while it comes up. */
function goIn(t) {
  const { canvas, crowd, lost } = base.painter;
  const alone = !lost && crowd.size === 1;
  take.seat(base, t, sig);
  if (!alone) return;
  canvas.style.visibility = '';
  fading = canvas.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 600, easing: 'ease-in-out' });
  fading.finished.then(() => crowd.size || (canvas.style.visibility = 'hidden'), () => {});
}
/** Its surface comes up over what was there, once, when its first picture is drawn; from then on there is no change of scene until the song is over. */
function showSpace(on) {
  if (inSpace === on) return;
  inSpace = on;
  const el = take.canvas;
  el.style.visibility = 'visible';
  const a = el.animate([{ opacity: on ? 0 : 1 }, { opacity: on ? 1 : 0 }], { duration: on ? 900 : 600, easing: 'ease-in-out', fill: 'forwards' });
  if (!on) a.finished.then(() => inSpace || (el.style.visibility = ''), () => {});
}
function leaveSpace() {
  if (!take?.able || !take.music) return;
  take.end();
  if (!inSpace) return;
  fading?.cancel();
  showSpace(false);
  base.into(Painter.of(velodySvg), ...middle());
}

/** The same words as text, for a phone that cannot draw letters, and for letters that a typeface does not have. */
function plainly(el) {
  el.setAttribute('layer', 'text');
  el.setAttribute('split', 'words');
  const p = document.createElement('p');
  p.className = 'v1';
  p.style.margin = '0';
  for (const b of el.querySelectorAll('b')) b.replaceWith(b.textContent);
  p.append(...el.childNodes);
  el.append(p);
}

const standing = new Float32Array(32);
let stands = 0;
/** The cut-out pictures and solid things of the scene as boxes, for the letters to fall on. `list`: what has just been measured for her. */
function noteThings(list) {
  stands = 0;
  for (const m of list) if (stands < 8 && !m.coming && m.h > 12 && !m.el.spared && m.el.matches('[data-material^="cut-"], [data-material$=".glb"]')) standing.set([m.x + m.w / 2, m.y + m.h / 2, m.w, m.h], stands++ * 4);
}

/** What is to be read or seen waits a moment until she has stepped aside. */
const blocked = (item) => {
  const inWay = item.marks ? (spot) => covers(item.marks, spot) : (spot) => !base.home && !!item.room && inTheWay(item.room, spot);
  return !ofSong(item.at) && wall() - (item.since ??= wall()) < 0.6 && inWay(base.pos) && !inWay(base.target);
};

/** When a cue that is due had been due: on the song's clock if it belongs to it, and on the wall. */
function dueOf(item) {
  const { at, came } = item;
  const l = due(item);
  return { song: ofSong(at) && l > -Infinity ? now() + l : null, wall: l === -Infinity ? came : wall() + l };
}
const after = (a, b) => (a.song != null && b.song != null ? a.song > b.song + 0.001 : a.wall > b.wall + 0.001);

/** A world that is being replaced stays until the picture of the next one is there. */
const unpainted = (item) => !item.painted && wall() - item.came < WORLD_WAIT && [...cues.values()].some((c) => c.layer === 'back' && c.leaving == null);

/** Its part of the song is over already. */
function expired({ el, stream }) {
  const L = el.getAttribute('line');
  const until = el.getAttribute('until') || (L && media.data?.lyrics?.[+L + 1] ? `line:${+L + 1}` : null);
  return !!until && ofSong(until) && left(until, stream) < 0;
}

/** Joining late (seek, reconnect, a slow model): what has passed is not shown, and nothing older replaces something newer. */
function outdated(item, name) {
  if (expired(item)) return true;
  if (!/^(add|scene|velody|dance)$/.test(item.op)) return false;
  const when = dueOf(item);
  if (queue.some((q) => q.id === item.id && q.stream === item.stream && q.op === item.op && q.ready && due(q) <= 0 && after(dueOf(q), when))) return true;
  return applied.has(name) && after(applied.get(name).due, when) && (item.op !== 'add' || cues.get(name)?.leaving === null);
}

/** The cue on screen that is this very cue already, in this moment or from the last one, or the same drawing in another place. */
const alike = (item, name) => [...cues.values()].find((c) => c.leaving == null && c.xml === item.xml && (c.stale ? c.id === item.id : c.key === name)) ?? slides(item, name);
const shows = (xml) => xml.slice(xml.indexOf('>'));
function slides(item, name) {
  const c = cues.get(name);
  return c?.stretches && !c.stale && c.layer === item.el.getAttribute('layer') && shows(c.xml) === shows(item.xml) ? c : undefined;
}

function drop(i) {
  queue[i].set?.gone();
  queue.splice(i, 1);
}

/** A transformation went wrong: the new one is simply there, the old one goes. */
function appear(c, name) {
  show(c.root);
  c.root.classList.add('is-in');
  for (const o of cues.values()) if (o !== c && o.id === c.id) letGo(o, new Set(), MORPH, 0.05);
  cues.set(name, c);
}

function pump() {
  const sung = queue.findIndex((q, i) => q.op === 'add' && q.ready && q.el.hasAttribute('line') && due(q) <= 0 && !queue.slice(0, i).some((o) => nameOf(o) === nameOf(q)));
  if (sung > 0) queue.unshift(...queue.splice(sung, 1)); // words come before anything else that is due
  const held = new Set(); // later cues of the same name wait for the earlier one
  for (let i = 0; i < queue.length; ) {
    const item = queue[i];
    const name = `${item.stream}/${item.id}`;
    if (held.has(name) || due(item) > 0) {
      i++;
      continue;
    }
    if (!item.ready || unpainted(item) || blocked(item)) {
      held.add(name);
      i++;
      continue;
    }
    if (outdated(item, name)) {
      drop(i);
      continue;
    }
    try {
      if (item.op === 'add' && !item.set && !alike(item, name)) { // set out of sight in one frame, performed in the next
        const at = performance.now();
        item.set = new Cue(name, item.stream, item.el, item.xml);
        did(`${item.id} set`, at);
        item.marks = marks(item.set).map((m) => ({ ...m, coming: true }));
        if (covers(item.marks, base.target) || (!base.home && covers(item.marks, base.pos))) giveWay();
        return;
      }
      const when = dueOf(item);
      queue.splice(i, 1);
      const at = performance.now();
      apply(item, name);
      did(`${item.id} ${item.op}`, at);
      if (item.op !== 'hand') applied.set(name, { wall: wall(), due: when });
    } catch (e) {
      console.warn('cue failed', name, e);
      const k = queue.indexOf(item);
      if (k >= 0) drop(k);
      else if (item.set?.root.isConnected) appear(item.set, name);
    }
    if (item.op === 'add' || item.op === 'patch') return; // one piece of work per frame
  }
}

/** The song went back: what belongs to later goes, the performer sends again what is needed now. */
function unsing(t) {
  for (const [key, a] of applied) if (a.due.song > t + 0.05) applied.delete(key);
  for (const c of cues.values()) if (ofSong(c.at) && due(c) > 0.05) c.leave();
}

// ------------------------------------------------------------------ fold, unfold, rotate

function refold() {
  const was = V;
  measure();
  if (was.w === V.w && was.h === V.h && JSON.stringify(was.safe) === JSON.stringify(V.safe)) return;
  letters?.size(roomOfLetters());
  take?.size(V.w, V.h, devicePixelRatio);
  // The first frame on the new screen is the old one, whole and centred; from there everything goes to its new place.
  const k = Math.min(1, V.w / was.w, V.h / was.h);
  const [dx, dy] = [(V.w - was.w * k) / 2, (V.h - was.h * k) / 2];
  for (const c of [...cues.values()]) {
    if ((c.box.full && (c.backdrop || c.stream === 'rest')) || (c.stream === 'rest' && c.place.startsWith('perch '))) {
      c.layout();
      continue;
    }
    if (c.box.full) {
      if (c.leaving == null) reshape(c);
      continue;
    }
    c.root.style.transformOrigin = `${-c.box.x}px ${-c.box.y}px`;
    c.root.style.transform = `translate(${dx}px, ${dy}px) scale(${k})`;
    reshape(c);
  }
  for (const q of queue) q.set?.layout();
  if (!inSpace) for (const v of velodies.values()) {
    Object.assign(v.pos, { x: v.pos.x * k + dx, y: v.pos.y * k + dy, r: v.pos.r * k });
    v.moved = null;
    if (v === base && resting() && v.placeExpr?.startsWith('perch ')) {
      const { x, y, r } = given(v.placeExpr);
      v.place(x, y, r, true);
    } else if (v === base && cues.size) giveWay();
    else if (v.placeExpr) seat(v);
    else if (v !== base) v.place(v.target.x * k + dx, v.target.y * k + dy, v.target.r * k);
    else base.place(...middle());
  }
  if (video) Object.assign(video.at, { x: video.at.x * k + dx, y: video.at.y * k + dy, w: video.at.w * k });
  for (const h of pending.values()) seatLight(h);
  greet();
}
addEventListener('resize', () => (question ? place() : refold())); // a waiting question takes its place again on the new screen

// ------------------------------------------------------------------ videos and solid things

// Opening the graphics card for 3D things holds the page for a quarter of a second, so it is done before the page is ready.
let solids = null;
const engine = import('./solids.js').then((m) => {
  m.warm();
  solids = m;
}).catch(() => {}); // without WebGL the flat pictures stay
const alphabet = lettersReady().then(() => {
  const canvas = Object.assign(document.createElement('canvas'), { id: 'letters' });
  layerEl.text.before(canvas);
  letters = new Letters(canvas);
  letters.size(roomOfLetters());
  letters.light(look());
  const surface = Object.assign(document.createElement('canvas'), { id: 'space' });
  byId('sky').after(surface);
  take = new Take(surface);
  take.still = STILL;
  if (take.able) take.size(V.w, V.h, devicePixelRatio);
  if (media.data) enterSpace();
}).catch((e) => console.warn('letters', e)); // without them words are text
const activeSolids = new Map(); // current figures, apart from those still in transition
function syncSolids(dt) {
  const spots = new Map();
  if (activeSolids.size) activeSolids.clear();
  for (const c of cues.values()) {
    if (c.leaving != null) continue;
    if (c.id === 'board' && !c.stale) {
      const board = c.body.querySelector(':scope > figure[data-assembly]');
      if (board) spots.set(`board:${c.stream}`, board);
    }
    for (const f of c.body.querySelectorAll('[data-material$=".glb"]')) {
      const key = f.dataset.material;
      if (!/^[\w.-]+\.glb$/.test(key)) continue; // a material name, never a path
      if (!spots.has(key) || !c.stale) spots.set(key, f);
      if (!c.stale && /^3d-[0-9a-f]{12}\.glb$/.test(key)) activeSolids.set(key, f);
    }
  }
  if (take?.able) for (const key of take.space.modelKeys) activeSolids.set(key, null);
  syncCredits(activeSolids); // the poster has the same credit, even without WebGL
  if (spots.size || solids?.state().length) solids?.sync(dt, spots, paint.colors[0], sig);
}

// A video is one lasting object. Cues only say where it is, so it keeps playing while the screen transforms around it.
const YT = 'https://www.youtube.com';
let video = null;
let chosen = null;
let sounding = false;
const refused = new Set();
const tellVideo = (func) => video?.frame.contentWindow?.postMessage(JSON.stringify({ event: 'command', func, args: [] }), YT);
function sound(on) {
  if (on !== sounding) tell({ type: 'video', playing: (sounding = on) });
}

function syncVideo(dt) {
  const spots = new Map();
  for (const c of cues.values()) {
    if (c.leaving != null) continue;
    for (const f of c.body.querySelectorAll('[data-material^="yt-"]')) {
      const id = f.dataset.material.slice(3);
      if (!spots.has(id) || spots.get(id).stale) spots.set(id, { f, stale: c.stale });
    }
  }
  if (!video && !spots.size) return;
  const fresh = [...spots].filter(([id, s]) => !s.stale && !refused.has(id)).map(([id]) => id);
  const id = spots.has(chosen) && !refused.has(chosen) ? chosen : video && spots.has(video.id) && (!fresh.length || fresh.includes(video.id)) ? video.id : fresh[0];
  if (video && video.id !== id) {
    const old = video;
    tellVideo('pauseVideo');
    sound(false);
    video = null;
    const gone = () => old.el.remove();
    old.el.animate([{}, { opacity: 0 }], { duration: 450, fill: 'forwards' }).finished.then(gone, gone);
  }
  if (!id) return;
  const r = spots.get(id).f.getBoundingClientRect();
  if (r.width < 60 || r.height < 34) return;
  const w = Math.min(r.width, (r.height * 16) / 9);
  const to = { x: r.left + (r.width - w) / 2, y: r.top + (r.height - (w * 9) / 16) / 2, w };
  if (!video) {
    const el = document.createElement('div');
    const frame = document.createElement('iframe');
    frame.allow = 'autoplay; encrypted-media; fullscreen; picture-in-picture';
    frame.allowFullscreen = true;
    frame.referrerPolicy = 'strict-origin-when-cross-origin';
    const quiet = WATCH || records.now.on ? '&mute=1' : ''; // on a big screen the phone makes the sound; in conversation support this sound does not pass the gateway, so a video that comes is seen and not heard
    frame.src = `${YT}/embed/${id}?autoplay=1${quiet}&playsinline=1&enablejsapi=1&rel=0&origin=${encodeURIComponent(location.origin)}`;
    frame.onload = () => frame.contentWindow.postMessage(JSON.stringify({ event: 'listening', id: 1 }), YT);
    el.append(frame);
    byId('players').append(el);
    video = { id, el, frame, at: { ...to }, base: 0, state: null };
  }
  const k = 1 - Math.exp(-dt * 14);
  for (const a of ['x', 'y', 'w']) video.at[a] = Math.abs(to[a] - video.at[a]) < 0.4 ? to[a] : lerp(video.at[a], to[a], k);
  if (video.at.w === to.w && video.base !== to.w) {
    video.base = to.w;
    Object.assign(video.el.style, { width: `${to.w}px`, height: `${(to.w * 9) / 16}px` });
  }
  const place = `translate(${video.at.x.toFixed(1)}px, ${video.at.y.toFixed(1)}px) scale(${(video.at.w / (video.base || to.w)).toFixed(4)})`;
  if (place !== video.place) video.el.style.transform = video.place = place;
}

addEventListener('message', (e) => {
  if (e.origin !== YT || !video || e.source !== video.frame.contentWindow) return;
  const m = JSON.parse(e.data);
  if (m.event === 'onError') refused.add(video.id);
  const state = m.event === 'onStateChange' ? m.info : m.info?.playerState;
  if (state == null) return;
  if (state === 1) video.el.classList.add('on');
  video.state = state;
  if (state !== 3) sound(state === 1); // 3 is a pause for breath in the middle of playing
});

// ------------------------------------------------------------------ predicted follow-ups

function showAsk(key, ask) {
  if (!key || !ask) return;
  const there = [...dock.querySelectorAll('.ask:not(.gone)')];
  if (there.length >= (APP || V.w < 600 ? 2 : 3) || there.some((b) => b.dataset.key === key)) return;
  const b = Object.assign(document.createElement('button'), { className: 'ask', textContent: ask });
  b.classList.toggle('right', there.some((other) => !other.classList.contains('right')));
  b.dataset.key = key;
  b.addEventListener('click', () => (APP ? tell({ type: 'say', text: ask }) : open({ key, ask })));
  dock.append(b);
  requestAnimationFrame(() => b.classList.add('on'));
}

// ------------------------------------------------------------------ the boss's words

// Each letter is a thing of its own: it lands as loud as it was spoken, letters that turn out to be others are exchanged
// where they stand, the rest close ranks, and when the words have been taken in they melt towards Velody.
const heardEl = byId('heard');
const heard = { seq: null, letters: [], timer: 0 };

/** Which letters of `a` stay, as index pairs of the longest common subsequence. */
function common(a, b) {
  const n = b.length + 1;
  const T = new Uint16Array((a.length + 1) * n);
  for (let i = a.length - 1; i >= 0; i--) for (let j = b.length - 1; j >= 0; j--) T[i * n + j] = a[i] === b[j] ? T[(i + 1) * n + j + 1] + 1 : Math.max(T[(i + 1) * n + j], T[i * n + j + 1]);
  const keep = new Map();
  for (let i = 0, j = 0; i < a.length && j < b.length; ) {
    if (a[i] === b[j]) keep.set(j++, i++);
    else if (T[(i + 1) * n + j] >= T[i * n + j + 1]) i++;
    else j++;
  }
  return keep;
}

function hear(text, seq) {
  text = text.trim();
  if (!text) return void (seq === heard.seq && melt()); // the words were not for Velody
  if (seq !== heard.seq) melt();
  heard.seq = seq;
  const alone = ![...cues.values()].some((c) => c.leaving == null);
  heardEl.classList.toggle('alone', alone);
  document.body.classList.add('hearing');
  const old = heard.letters;
  const from = old.map((l) => l.el.getBoundingClientRect());
  const chars = [...text];
  const keep = common(old.map((l) => l.ch), chars);
  const stays = new Set(keep.values());
  const letters = chars.map((ch, j) => {
    if (keep.has(j)) return old[keep.get(j)];
    const el = Object.assign(document.createElement('b'), { textContent: ch });
    el.style.fontWeight = String(Math.round(480 + 420 * clamp(sig.mic * 1.4, 0, 1)));
    return { ch, el, fresh: true };
  });
  const line = document.createElement('p');
  let word = null;
  for (const l of letters) {
    if (!l.ch.trim()) {
      word = null;
      line.append(l.el);
    } else {
      if (!word) line.append((word = document.createElement('span')));
      word.append(l.el);
    }
  }
  heardEl.querySelector('p:not(.gone)')?.remove();
  heardEl.append(line);
  fitCaption(line);
  const to = letters.map((l) => l.el.getBoundingClientRect());
  const size = parseFloat(line.style.fontSize);
  let n = 0;
  letters.forEach((l, j) => {
    if (l.fresh) {
      l.fresh = false;
      l.el.animate([{ opacity: 0, translate: '0 .45em', scale: 1.12 + sig.mic * 0.5 }, {}], { duration: 420, delay: Math.min(n++, 14) * 22 + (stays.size < old.length ? 90 : 0), easing: 'cubic-bezier(.25,.4,.2,1)', fill: 'backwards' });
      return;
    }
    const a = from[keep.get(j)];
    const [dx, dy] = [a.left + a.width / 2 - to[j].left - to[j].width / 2, a.top + a.height / 2 - to[j].top - to[j].height / 2];
    if (Math.abs(dx) + Math.abs(dy) > 0.5 || Math.abs(l.size - size) > 0.4) {
      for (const an of l.el.getAnimations()) if (an.id === 'slide') an.cancel();
      l.el.animate([{ translate: `${dx.toFixed(1)}px ${dy.toFixed(1)}px`, scale: (a.height / to[j].height).toFixed(3) }, {}], { id: 'slide', duration: 420, easing: EASE });
    }
  });
  for (const l of letters) l.size = size;
  old.forEach((l, i) => !stays.has(i) && l.ch.trim() && dissolve(l, from[i], 150, 0, [0, 0]));
  heard.letters = letters;
  clearTimeout(heard.timer);
  heard.timer = setTimeout(waitToMelt, 2600);
}
/** While the boss is still speaking the words stay a little longer. */
function waitToMelt() {
  if (level.state !== 'listening' || heard.patient) melt();
  else {
    heard.patient = true;
    heard.timer = setTimeout(waitToMelt, 3000);
  }
}

/** A letter leaves the line and fades where it stood. */
function dissolve(l, r, ms, delay, [x, y]) {
  const o = getComputedStyle(l.el).opacity;
  l.el.classList.add('loose');
  Object.assign(l.el.style, { left: `${r.left}px`, top: `${r.top}px`, fontSize: `${l.size}px` });
  heardEl.append(l.el);
  for (const a of l.el.getAnimations()) a.cancel();
  l.el.animate([{ opacity: o }, { opacity: 0, translate: `${x}px ${y}px`, scale: ms > 200 ? 0.7 : 0.94, filter: ms > 200 ? 'blur(5px)' : 'none' }], { duration: ms, delay, easing: 'ease-in', fill: 'both' }).finished.then(() => l.el.remove(), () => {});
}

function melt() {
  clearTimeout(heard.timer);
  heard.patient = false;
  if (!heard.letters.length) return;
  const rects = heard.letters.map((l) => l.el.getBoundingClientRect());
  const { x, y } = base.pos;
  heard.letters.forEach((l, i) => {
    const r = rects[i];
    if (l.ch.trim()) dissolve(l, r, 520, i * 11, [(x - r.left) * 0.22, (y - r.top) * 0.22]);
  });
  heardEl.querySelector('p')?.remove();
  heard.letters = [];
  document.body.classList.remove('hearing');
}

// ------------------------------------------------------------------ touch

const touchEl = byId('touch');
/** The first answer to a finger is light, in the same frame. */
function light(x, y) {
  const d = document.createElement('i');
  Object.assign(d.style, { left: `${x}px`, top: `${y}px` });
  touchEl.append(d);
  d.animate([{ opacity: 0.5, scale: 0.25 }, { opacity: 0 , scale: 1 }], { duration: 620, easing: 'cubic-bezier(.1,.7,.3,1)' }).finished.then(() => d.remove(), () => {});
}

// A song's player leaves the screen when the app says so (dimControls). The touch that brings it back does nothing else: nothing that lay hidden
// under the finger is pressed, and it neither pauses the song nor counts as a tap on her.
const WAKE_MS = 300; // the app may bring the player back before the page hears of that very touch
let veiled = false; // the player is hidden over a song
let unveiled = -Infinity; // when it last came back
let waking = false; // whether the gesture under way, or the one just ended, is such a touch
// Whether a finger that lands now only wakes the player. What stays on the screen over a hidden player works with one touch.
const wakes = (e) => (veiled || performance.now() - unveiled < WAKE_MS) && !e.target.closest('#queue button, #sign.on, #kept.new, #onair, #solid-credits');
addEventListener('pointerdown', (e) => {
  if (e.isPrimary) waking = wakes(e);
}, true);
addEventListener('click', (e) => {
  if (!waking || !e.detail) return; // a key's click has no count, and passes
  e.preventDefault();
  e.stopPropagation();
}, true);

let press = null;
addEventListener('pointerdown', (e) => {
  if (e.target.closest('#sheet, #gear, #question, #cards, #sign, #onair, #support, #player, #kept, #archive, #queue button, #solid-credits')) return;
  const say = e.target.closest('button[data-say]');
  const thing = e.target.closest('#dock button, [data-material]');
  const find = resting() && base.placeExpr?.startsWith('perch ') && !song.id && !question && !say && !e.target.closest('button, a, input, #dock, #records, #queue, #archive');
  const { x, y, r } = base.pos;
  const her = !song.id && !say && !thing && Math.hypot(e.clientX - x, e.clientY - y) < Math.max(r * 1.15, 34);
  press = { id: e.pointerId, x: e.clientX, y: e.clientY, her, free: !say && !thing && !her, find: find ? moment : null, wakes: wakes(e) }; // a second finger has its own answer
  base.look(e.clientX, e.clientY);
  if (say || e.target.closest('#dock button')) light(e.clientX, e.clientY);
  if (her) {
    base.touch(e.clientX, e.clientY);
    press.timer = setTimeout(() => {
      press = null;
      tell({ type: 'hold' });
    }, 450);
  }
});
addEventListener('pointermove', (e) => {
  if (press?.id !== e.pointerId) return;
  base.look(e.clientX, e.clientY);
  if (Math.hypot(e.clientX - press.x, e.clientY - press.y) > 14) lift();
});
function lift() {
  clearTimeout(press?.timer);
  press = null;
}
addEventListener('pointercancel', lift);
addEventListener('pointerup', (e) => {
  if (press?.id !== e.pointerId) return;
  const { her, free, find, wakes: woke } = press;
  lift();
  if (waking || woke || e.target.closest('#player')) return;
  if (find === moment && resting() && !song.id && base.placeExpr?.startsWith('perch ')) {
    base.placeExpr = 'home';
    ownPlace = base.moved = propsListener = null;
    base.setProps([]);
    seat(base);
    return;
  }
  if (her) tell({ type: 'tap' });
  else if (free && (APP ? song.id : media.data)) {
    if (APP) tell({ type: 'music', action: song.playing ? 'pause' : 'resume' });
    else if (media.audio?.paused) media.audio.play();
    else media.audio?.pause();
  }
});
addEventListener('contextmenu', (e) => e.preventDefault());

/** A question with buttons that waits for the boss (#86), from the stage server or from the app. It stays
 * above whatever the screen shows; a button's touch is an answer bound to that question, never speech. */
let question = null;
function ask(m) {
  const box = byId('question');
  if (m.done) {
    if (question && question.id !== m.id && m.id) return; // the end of an older question leaves this one
    question = null;
    box.hidden = true;
    document.body.classList.remove('asked');
    place();
    return;
  }
  if (question && question.id === m.id) return; // told again by the other line: his touch is not undone
  question = m;
  box.querySelector('p').textContent = m.text || '';
  box.querySelector('div').replaceChildren(...(m.buttons || []).map((b) => {
    const el = document.createElement('button');
    el.textContent = b.label;
    el.dataset.answer = b.answer;
    return el;
  }));
  box.classList.remove('chosen');
  box.hidden = false;
  document.body.classList.add('asked');
  place();
}

/** The card takes a place of its own so nothing it covers is blocked: under a portrait screen it sits above the
 *  gesture area, and the caption and the follow-ups step above it; on a wide screen it is a column at the right,
 *  away from Velody and out of the screen's safe area. */
function questionPlace(w, h, cardW, cardH, lift) {
  if (w > h) return { side: true, x: w - cardW - 12, y: Math.max(84, Math.min(h - lift - 8 - cardH, Math.round((h - cardH) / 2))), w: cardW, h: cardH, lift };
  return { side: false, x: Math.round((w - cardW) / 2), y: h - lift - cardH, w: cardW, h: cardH, lift };
}
/** The room a waiting question has. Portrait: a strip above the gesture area that never covers Velody's body and is
 * at most a quarter of the screen (the caption melts by itself; it is not moved for the card). Wide: a column at the right. */
function questionRoom(w, h, app, controlsTop = h) {
  const lift = Math.max(app ? 120 : 92, h - controlsTop + 8);
  const orbBottom = h * 0.46 + Math.min(w, h) * 0.13; // her body, not her touch area
  if (w > h) {
    const bottom = Math.max(0, h - controlsTop);
    return { lift: bottom, maxHeight: Math.max(0, h - bottom - 84 - 8) };
  }
  return { lift, maxHeight: Math.max(0, Math.min(h * 0.25, h - lift - 8 - orbBottom)) };
}
/** The caption's letters are made to fit the room they have (26 % of the height alone, a row above the follow-ups otherwise). */
function fitCaption(line) {
  if (!line) return;
  const alone = heardEl.classList.contains('alone');
  const room = alone ? V.h * 0.26 : 96;
  for (let size = alone ? 38 : 24; size >= 15; size -= 1) {
    line.style.fontSize = `${size}px`;
    if (line.offsetHeight <= room) break;
  }
}
let placedHeight = -1;
function place() {
  const box = byId('question');
  const words = question && lesson && [...cues.values()].find((c) => c.leaving == null && c.id === 'lead'); // in a lesson the card stands where her words were, and the board stays as it is
  const side = !!question && !words && innerWidth > innerHeight;
  document.body.classList.toggle('asked-side', side);
  box.style.maxHeight = '';
  if (question) {
    const W = innerWidth, H = innerHeight;
    // The card never covers Velody's body, whatever it has to say: beyond its room it scrolls, and says so.
    const at = words?.box;
    const controlsTop = !at && transport && !transport.root.hidden
      ? transport.root.querySelector('.transport').getBoundingClientRect().top : H;
    const room = at ? { maxHeight: at.h * 1.9 } : questionRoom(W, H, APP, controlsTop);
    box.style.maxHeight = `${room.maxHeight}px`;
    const cardW = at ? Math.min(520, at.w) : Math.min(side ? 300 : 520, side ? Math.round(W * 0.34) : W - 24);
    box.style.width = `${cardW}px`;
    const cardH = Math.min(box.offsetHeight, room.maxHeight);
    const p = at ? { x: at.x, y: at.y + at.h - cardH } : questionPlace(W, H, cardW, cardH, room.lift);
    Object.assign(box.style, { left: `${p.x}px`, top: `${p.y}px` });
    placedHeight = box.offsetHeight;
    showMore();
  } else {
    placedHeight = -1;
  }
  refold(); // what stands on the screen takes the safe area that is left
}
/** Whether the card has more below than it shows: a fade and a small "Show more" say so until he has scrolled to the end. */
function showMore() {
  const box = byId('question');
  const more = question && box.scrollHeight - box.scrollTop > box.clientHeight + 2;
  box.classList.toggle('more', more);
}
byId('question').addEventListener('scroll', showMore);
// The card's own height can change after it was placed (text that wraps once its font is there): place it again then.
new ResizeObserver(() => { if (question && byId('question').offsetHeight !== placedHeight) place(); }).observe(byId('question'));
byId('question').addEventListener('click', (e) => {
  const b = e.target.closest('button[data-answer]');
  if (!b || !question) return;
  const box = byId('question');
  box.classList.add('chosen'); // his touch is lit at once; the others step back until the question ends
  b.classList.add('v-said');
  tell({ type: 'answer', id: question.id, answer: b.dataset.answer });
  if (!APP) open({ ask: b.dataset.answer });
});

stageEl.addEventListener('click', (e) => {
  const steer = e.target.closest('button[data-do]');
  if (steer) return send({ type: 'steer', do: steer.dataset.do });
  const say = e.target.closest('button[data-say]');
  if (say && e.isTrusted) {
    const root = say.closest('.cue');
    say.classList.add('v-said'); // it stays lit, the others step back, until the answer comes
    root.classList.add('v-choosing');
    setTimeout(() => {
      say.classList.remove('v-said');
      root.classList.remove('v-choosing');
    }, 8000);
    if (APP) tell({ type: 'say', text: say.dataset.say });
    else open({ ask: say.dataset.say });
    return;
  }
  const f = e.target.closest('[data-material^="yt-"]');
  if (!f) return;
  const id = f.dataset.material.slice(3);
  if (refused.has(id)) window.open(`${YT}/watch?v=${id}`, '_blank');
  else chosen = id;
});

// ------------------------------------------------------------------ the server

let ws = null;
let got = {}; // stream -> the last cue received, so that a lost link continues where it broke
let screenId = null; // which of the server's screens this is
const send = (m) => ws?.readyState === 1 && !WATCH && ws.send(JSON.stringify(m));
let postcardMinutes = 40;
const greet = () => send({ type: 'hello', version: 'cuestream/1', device: Q.get('device') || 'browser', app: APP, w: V.w, h: V.h, safe: V.safe, dpr: devicePixelRatio, have: got, moment: screenId, seen: leftAt == null, onair: onAir, postcardMinutes });

// The page lives as long as the app. When the server comes back with other files, the page makes room for its successor as
// soon as nobody would notice: no song, nobody speaking, no question waiting, nothing on the screen that he may be reading, now or
// when he comes back.
const FILES = ['./', 'stage.js', 'player.js', 'player.css', 'lesson.js', 'pace.js', 'velody.js', 'liquid.js', 'body.js', 'clearance.js', 'face.js', 'score.js', 'tailor.js', 'wardrobe.js', 'moves.js', 'dance.js', 'dance/dances.json', 'dance/recorded.json', 'ground.js', 'solids.js', 'credits.js', 'letters.js', 'type.js', 'ink.js', 'field.js', 'signs.js', 'core.js', 'core.wasm', 'tumble.js', 'spell.js', 'take.js', 'song-models.js', 'thin.js', 'way.js', 'blocking.js', 'obstacles.js', 'encore.js', 'ensemble.js', 'spectacle.js', 'singalong.js', 'singer.js', 'verses.js', 'space.js', 'matter.webp', 'forms.js', 'bake.js', 'cards.js', 'cards.css', 'records.js', 'archive.js', 'queue.js', 'fit.js'];
FILES.push('assembly.js', 'gestures.js');
const versions = () => Promise.all(FILES.map((f) => fetch(f, { cache: 'no-cache' }).then((r) => (r.ok ? r.headers.get('etag') : null)))).then((v) => (v.includes(null) ? null : v.join()), () => null);
let version = versions();
let outgrown = 0;
const resting = () => streams.size > 0 && [...streams.keys()].every((id) => id === 'rest'); // her own world: nothing in it is to be read
const idle = () => !playing() && (level.state === 'idle' || (records.now.on && level.state === 'listening')) && !question && !cards.busy && !records.isOpen && !sounding && !heard.letters.length && !pending.size && (resting() || !(cues.size || queue.length));
async function compare() {
  const [mine, now] = [await version, await versions()];
  if (!mine) version = Promise.resolve(now); // it was not there to be asked when this page began
  else if (now && now !== mine) outgrown ||= setInterval(() => idle() && location.reload(), 2000);
}

let greeted = false;
let unlinked = false; // the app lost its link
function connect(anew = false) {
  if (ws && ws.readyState < 2) {
    if (!anew || !ws.readyState) return;
    ws.onclose = ws.onmessage = null; // the link was away: this socket may be dead without knowing it
    ws.close();
  }
  ws = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws${location.search}`);
  ws.onopen = () => {
    if (greeted) {
      subTasks.take([]);
      compare();
    }
    greeted = true;
    greet();
    send({ type: 'archive', do: 'count' });
    if (level.state !== 'idle') send({ type: 'signal', voice: level.state });
  };
  ws.onmessage = (e) => handle(JSON.parse(e.data));
  ws.onclose = () => {
    bigScreen = false; // it is said again when the line is back and one is there
    showOnAir();
    setTimeout(connect, 1500);
  };
}

// Conversation support lies above all of it.
const records = new Records({ send });
if (WATCH) records.sign.remove(); // a control of the phone's: from a big screen nothing could be done with it, and it would not know the state
const archive = new Archive({ send });
if (WATCH) archive.sign.remove();
const cards = new Cards({ send, open: (record) => records.open(record) });
const subTasks = new Queue({ change: () => measure(), send: WATCH ? null : send }); // the sub-tasks of his agent that wait or run, as pills; what is drawn from now on leaves their row free
const way = new Way({ send: WATCH ? null : send });

// Whether the big screens at a talk may show this page. Only he turns it on; it is kept while the app lives, and said again to a server
// that has started anew.
const airEl = byId('onair');
if (!WATCH) {
  const signs = el('div', 'k-signs');
  records.sign.before(signs);
  signs.append(records.sign, airEl);
}
let onAir = sessionStorage.getItem('onair') === '1';
let bigScreen = false; // whether one is there
let nativeControls = false; // only an app with a switch in its settings hands the page this responsibility
let atRest = null;
let atSong = false; // a song is loaded and nothing here waits for him
let appHides = false; // what the app last asked
function dimControls(hidden) {
  appHides = hidden;
  shade();
}
/** The app's controls go, and the page's go with them: at rest, or over a song that asks nothing of him. */
function shade() {
  const dim = appHides && (atRest || atSong);
  if (veiled && !dim) unveiled = performance.now();
  veiled = dim && atSong;
  document.body.classList.toggle('scenery', dim);
  transport.root.inert = dim;
  records.sign.inert = dim && !records.now.on;
  archive.sign.inert = dim && !archive.fresh;
  dock.inert = dim;
}
function reportStandby() {
  const asked = question || video || records.isOpen || archive.isOpen || lesson || pending.size || cards.cards.size || heard.letters.length;
  const free = !asked && !song.id && !media.data && !subTasks.pills.length && (level.state === 'idle' || (records.now.on && level.state === 'listening')) &&
    (streams.size ? streams.size === 1 && streams.has('rest') : !cues.size && !queue.length);
  // The song's own stream, lines and player do not count, nor does 'listening': the microphone stays open through a song. Pills do not either:
  // their row stays on the screen, and the count of open decisions can stand there for days.
  const sung = !!song.id && !asked && !transport.open && !way.shown && level.state !== 'thinking' && level.state !== 'speaking' &&
    streams.size === streams.has('song') + streams.has('rest');
  if (free === atRest && sung === atSong) return;
  atRest = free;
  atSong = sung;
  if (free || sung) shade();
  else dimControls(false);
  tell({ type: 'standby', idle: free, song: sung });
}

function showOnAir() {
  airEl.className = onAir ? (bigScreen ? 'on' : 'on rests') : bigScreen ? 'there' : '';
  const label = airEl.lastElementChild;
  airEl.hidden = nativeControls && !onAir;
  label.textContent = !onAir ? 'Cast' : bigScreen ? 'Casting' : 'Waiting';
  if (onAir && !bigScreen) label.append(nativeControls ? el('span', 'k-detail', ' to cast') : ' to cast');
  if (nativeControls && onAir) label.append(' · Stop');
  airEl.setAttribute('aria-label', label.textContent);
  airEl.setAttribute('aria-pressed', onAir);
  tell({ type: 'onair', on: onAir && bigScreen }); // her voice comes out of the computer then, and the app listens otherwise
  if (nativeControls) tell({ type: 'broadcast', enabled: onAir, watching: bigScreen });
}
function setOnAir(on) {
  if (on === onAir) return;
  onAir = on;
  sessionStorage.setItem('onair', on ? '1' : '');
  showOnAir();
  send({ type: 'onair', on });
  if (on) archive.close();
  send({ type: 'archive', do: 'count' });
  if (on) tellAgain(); // the song and her voice are not on the screen the server keeps
}
if (WATCH || !APP) airEl.remove();
else {
  showOnAir();
  airEl.addEventListener('click', () => setOnAir(!nativeControls && !onAir));
}

let lesson = null;
/** Her voice moves the board of a lesson. */
function follow(msg, owner = lesson, at = performance.now()) {
  if (!owner || owner !== lesson || owner.stream !== msg.stream) return;
  if (msg.done) return owner.rest();
  const elapsed = (performance.now() - at) / 1000;
  if (!owner.all('[data-id], figure[data-assembly]').length) {
    if (elapsed < msg.wait + msg.lasts) owner.later(0.05, () => follow(msg, owner, at));
    return;
  }
  owner.say({ ...msg, wait: msg.wait - elapsed });
}

if (WATCH) addEventListener('message', (e) => { // the page around it, which the server has let in, passes on a question that was touched there
  if (e.source === parent && e.data?.velody === 'say' && ws?.readyState === 1) ws.send(JSON.stringify({ type: 'say', text: String(e.data.text) }));
});

// What only the app knows, kept for a big screen that shows this one.
const appSaid = {};
const tellAgain = () => { for (const m of Object.values(appSaid)) if (m.type !== 'heard') send({ type: 'show', m }); };
function tellBigScreen(m) {
  if (!['voice', 'heard', 'music'].includes(m.type)) return;
  appSaid[m.type] = m;
  if (bigScreen) send({ type: 'show', m });
}

const modelSel = byId('model');
function handle(msg) {
  takeIn(msg);
  document.body.classList.toggle('answering', streams.size > 0 && !resting()); // something stands there that he reads
}
function takeIn(msg) {
  if (msg.type === 'outside') return outside.update(msg);
  if (msg.type === 'watched') {
    bigScreen = msg.on; // said again for each one that comes: it does not know yet where the song is
    showOnAir();
    if (msg.on) tellAgain();
    return;
  }
  if (WATCH && msg.type === 'onair') return void parent.postMessage({ velody: 'onair' }, '*'); // he has just sent his phone here
  if (msg.type === 'touched') return void (APP && tell({ type: 'say', text: msg.text })); // on the big screen, for him
  if (WATCH && msg.type === 'phone') return void window.velody.receive(msg.m);
  if (WATCH && msg.type === 'shape') return void parent.postMessage({ velody: 'shape', w: msg.w, h: msg.h, here: msg.here }, '*'); // the page around it makes a phone of this size
  if (msg.type === 'cue') {
    if (msg.seq) got[msg.stream] = Math.max(got[msg.stream] ?? 0, msg.seq);
    receiveCue(msg.stream, msg.xml);
  } else if (msg.type === 'moment') {
    screenId = msg.id;
    parcel = null;
    carry();
    mood('think');
  } else if (msg.type === 'stream') {
    if (!streams.has(msg.id)) streams.set(msg.id, { start: wall() }); // a page that comes late hears only of its end
    streams.get(msg.id).open = msg.state === 'start';
    if (msg.state === 'start') {
      if (!base.home) mood('think');
    } else {
      later(() => [...streams.values()].some((s) => s.open) || settle(), 600);
    }
  } else if (msg.type === 'data' && msg.key?.startsWith('glyphs')) { // for the song, and for an answer that is shown while it plays
    letters?.learn(msg.value);
    if (media.data) take?.verses?.learn(msg.value);
  } else if (msg.type === 'data' && msg.key?.startsWith('troupe')) {
    collect(msg.value);
  } else if (msg.type === 'data' && msg.key === 'music') {
    delete msg.value.ensemble; // only a separate, complete package may supply a group
    if (transport) msg.value.sleeve = true;
    if (media.data?.id && media.data.id === msg.value.id && media.data.troupe === msg.value.troupe) { // measured better meanwhile; the song goes on
      Object.assign(media.data, msg.value);
      controls();
      rehearse();
      choreograph();
      for (const c of [...cues.values(), ...queue.map((q) => q.set).filter(Boolean)]) c.time();
      take?.play(media.data);
      return;
    }
    account();
    gather(msg.value);
    media.data = msg.value;
    controls();
    yieldAll();
    base.wardrobe.begin(patterns);
    rehearse();
    choreograph();
    pace.start(performance.now(), MIDDLE); // in the middle, whatever came before it, and more as soon as there is room
    enterSpace();
    tune();
    if (msg.value.url && !APP) media.audio = Object.assign(new Audio(msg.value.url), { preload: 'auto' });
  } else if (msg.type === 'data' && msg.key === 'taste') {
    if (media.data?.id === msg.value.id) { // what kind of music it is; the music itself goes on
      media.data.taste = msg.value;
      rehearse();
    }
  } else if (msg.type === 'data' && msg.key === 'space') {
    surroundings = msg.value;
    settleIn();
  } else if (msg.type === 'data' && msg.key === 'made') {
    ownThings = msg.value.made;
    take?.models.know(ownThings);
  } else if (msg.type === 'dance') {
    dances.set(msg.id, msg.plan);
    if (dances.size > 8) dances.delete(dances.keys().next().value);
    if (media.data?.id === msg.id) choreograph();
  } else if (msg.type === 'play') {
    if (!media.audio) return;
    media.audio.onplaying = () => setPerforming(true);
    media.audio.onended = media.audio.onpause = () => setPerforming(false);
    media.audio.play().catch(() => {});
  } else if (msg.type === 'lesson') {
    lesson?.rest();
    lesson = new Lesson(msg.acts, () => ['board', 'lead'].map((id) => cues.get(`${msg.stream}/${id}`)?.root).filter(Boolean));
    lesson.stream = msg.stream;
    lesson.put(0);
  } else if (msg.type === 'saying') follow(msg);
  else if (msg.type === 'say') {
    if (APP) return;
    hear(msg.text, `said ${++serial}`);
    heardEl.classList.remove('alone'); // the answer comes in the same breath, and stands where the words of an empty screen would
  } else if (msg.type === 'question') ask(msg);
  else if (msg.type === 'support') {
    records.state(msg.state);
    records.sign.inert = document.body.classList.contains('scenery') && !records.now.on;
  }
  else if (msg.type === 'queue') subTasks.take(msg.jobs);
  else if (msg.type === 'navigation') way.take(msg);
  else if (msg.type === 'card') cards.take(msg);
  else if (msg.type === 'records' || msg.type === 'day') records.take(msg);
  else if (msg.type === 'archive') archive.take(msg);
  else if (msg.type === 'clear') {
    screenId = msg.id ?? screenId;
    rest();
  }
  else if (msg.type === 'models') {
    modelSel.replaceChildren(...msg.models.map((m) => Object.assign(document.createElement('option'), { value: m, textContent: m })));
    if (msg.default) modelSel.value = msg.default;
  }
}

/** Asks from the page itself, without the app. */
function open(req) {
  carry();
  mood('think');
  send({ type: 'open', model: Q.get('model') || modelSel.value, ...req });
}

// ------------------------------------------------------------------ the app

let asleep = null;
/** While nobody can see the screen it does no work at all; when it returns, everything goes on from where it was. */
function present(on) {
  if (on === (leftAt == null)) return;
  send({ type: 'signal', seen: on });
  if (!on) {
    leftAt = performance.now();
    cancelAnimationFrame(frame);
    asleep = { video: video?.state === 1, animations: document.getAnimations().filter((a) => a.playState === 'running') };
    for (const a of asleep.animations) a.pause();
    tellVideo('pauseVideo');
    return;
  }
  away += performance.now() - leftAt;
  leftAt = null;
  for (const a of asleep.animations) if (a.playState === 'paused') a.play();
  if (asleep.video) tellVideo('playVideo');
  last = performance.now();
  pace.resume(last);
  frame = requestAnimationFrame(loop);
}
document.addEventListener('visibilitychange', () => present(!document.hidden));

window.velody = {
  standby() {
    if (!APP || WATCH || !window.velodyNative) return;
    atRest = null;
    dimControls(false);
    nativeControls = true;
    showOnAir();
    reportStandby();
  },
  broadcast(on) {
    if (nativeControls && typeof on === 'boolean') setOnAir(on);
  },
  dimControls(hidden) {
    if (nativeControls) dimControls(hidden === true);
  },
  receive(m) {
    tellBigScreen(m);
    if (m.type === 'voice') {
      level.mic = m.mic;
      level.voice = m.voice;
      if (level.state !== m.state) {
        level.state = m.state;
        send({ type: 'signal', voice: m.state });
        if (m.state !== 'listening' && heard.letters.length) {
          clearTimeout(heard.timer);
          heard.timer = setTimeout(melt, 1100);
        }
      }
      base.voice(m);
    } else if (m.type === 'heard') hear(m.text, m.seq);
    else if (m.type === 'question') ask(m);
    else if (m.type === 'music') followSong(m);
    else if (m.type === 'playlist') transport?.listing(m);
    else if (m.type === 'visible') present(m.on);
    else if (m.type === 'postcard' && m.minutes !== postcardMinutes) {
      postcardMinutes = m.minutes;
      greet();
    }
    else if (m.type === 'heat') {
      pace.warm(m.status);
      tune();
    } else if (m.type === 'link') {
      mood(m.online ? 'calm' : 'sleepy');
      if (m.online) connect(unlinked);
      unlinked = !m.online;
    }
  },
  /** The back gesture: true when the page had something to go back from. */
  back() {
    const sheet = byId('sheet');
    if (archive.back() || records.back()) return true;
    if (transport?.back()) return true;
    if (sheet.classList.contains('open')) sheet.classList.remove('open');
    else if (resting()) return false; // there is nothing behind it
    else if (cues.size || queue.length || base.home) {
      rest();
      send({ type: 'cleared' });
    } else return false;
    return true;
  },
};

// ------------------------------------------------------------------ the page's own controls, without the app

if (!APP) {
  const sheet = byId('sheet');
  byId('gear').addEventListener('click', () => sheet.classList.toggle('open'));
  const interval = byId('postcard-minutes');
  interval.value = localStorage.getItem('postcardMinutes') || '40';
  postcardMinutes = Number(interval.value);
  interval.onchange = () => {
    localStorage.setItem('postcardMinutes', interval.value);
    postcardMinutes = Number(interval.value);
    greet();
  };
  byId('ask').addEventListener('submit', (e) => {
    e.preventDefault();
    const q = e.target.elements.q;
    if (!q.value.trim()) return;
    sheet.classList.remove('open');
    open({ ask: q.value.trim() });
    q.value = '';
    q.blur();
  });
  sheet.addEventListener('click', (e) => e.target === sheet && sheet.classList.remove('open'));
  const clock = byId('clock');
  const show = () => (clock.textContent = new Date().toTimeString().slice(0, 5));
  show();
  setInterval(show, 10000);
}

// ------------------------------------------------------------------ the frame loop

/** What the pace allows, put into effect. */
function tune() {
  const { glow, fine } = pace.has;
  stageEl.classList.toggle('v-plain', !glow);
  document.body.classList.toggle('v-hot', pace.hot);
  if (base.painter.canvas) base.painter.refine(fine);
}

/** The song is over, or another one begins: the server hears how it went on this phone. */
function account() {
  if (media.data && pace.count.frames > 300) send({ type: 'pace', song: media.data.title ?? '', w: V.w, h: V.h, dpr: devicePixelRatio, ...pace.report() });
  pace.begin();
}

let lineSeen = -1;
/** Between two lines: the only time something may come back. Most lines follow each other without a rest, so the change
 *  itself counts, too. */
function quiet() {
  const changed = sig.line !== lineSeen;
  lineSeen = sig.line;
  return !media.data?.lyrics || sig.line < 0 || !playing() || changed || sig.lineP >= 1;
}

// How long the page's own thread is taken by one frame: script, style, layout and paint. A message sent from the frame comes after them.
let busy = 0;
let started = 0;
const painted = new MessageChannel();
painted.port1.onmessage = () => (busy = Math.max(busy, performance.now() - started));

let last = performance.now();
let frame = 0;
let frames = 0;
let owed = 0; // time Velody has not moved yet
function loop(ts) {
  frame = requestAnimationFrame(loop);
  if (!pace.due(ts, !!media.data)) return;
  const what = doing.join(', ');
  doing = [];
  started = performance.now();
  const between = quiet();
  if (pace.frame(ts, Math.max(busy, started - ts), what) || (between && pace.rise(ts))) tune();
  busy = 0;
  painted.port2.postMessage(0);
  const dt = clamp((ts - last) / 1000, 0.001, 0.05);
  last = ts;
  frames++;
  const covered = way.shown; // the map of the way lies over the stage: nothing under it is drawn
  if (outside.until && !covered) outside.frame(dt, !media.data && (!streams.size || resting()), !!media.data);
  const t = now();
  // Everything that measures comes first, while the page is still laid out from the last frame.
  let at = performance.now();
  const done = (name) => {
    did(name, at);
    at = performance.now();
  };
  for (const g of ghosts) if (g.moving) aim(g);
  syncVideo(dt);
  mindWords();
  done('words minded');
  mindInk();
  done('ground');
  updateSignals(t, dt);
  sceneListener?.write();
  propsListener?.write();
  for (const [key, c] of cues) if (!c.frame(t)) cues.delete(key);
  for (let i = ghosts.length - 1; i >= 0; i--) if (!stepGhost(ghosts[i])) ghosts.splice(i, 1);
  visit();
  done('cues');
  if (media.data && playing()) {
    score.step(t, perform);
    score.early(t, tailor);
  }
  owed += dt;
  const inside = !!media.data && take?.ready; // she and the words are in the space of the song
  if (inside && (inSpace || take.stands(t))) {
    if (base.painter === take.painter) take.seat(base, t, sig);
    else goIn(t);
  }
  if (asks !== (inside && playing() && take.asks(t))) tell({ type: 'sing', on: (asks = !asks) }); // his voice does not turn the song down then
  if (covered) owed = 0;
  else if ((media.data && pace.hot) || frames % pace.has.rate === 0) { // of half as many frames each has its own
    for (const [id, v] of velodies) {
      if (!v.frame(wall(), owed, sig) && id !== 'velody') {
        v.dispose();
        velodies.delete(id);
      }
    }
    owed = 0;
  } else if (inside && base.painter === take.painter && base.dances > 0.5 && base.dancer.score && playing()) {
    base.frame(wall(), owed, sig, true);
  }
  done('Velody');
  if (base.dancer.queue?.length && performance.now() - ts < 6) base.dancer.prepare();
  if (inside && !covered) {
    const drawn = take.frame(t, dt, sig, pace.has, base, pace.step);
    done('space');
    if (drawn) showSpace(true);
  }
  if (letters?.type.order?.length || letters?.type.count) {
    letters.move(t, pace.step, null, 0, standing, stands);
    done('letters moved');
    letters.draw();
    done('letters');
  }
  pump();
  if (nativeControls) reportStandby();
  done('pump');
  syncSolids(dt); // last: whatever goes wrong in there, the screen goes on
  done('solids');
  if (media.data && playing() && wall() - clockSent > 1) sendClock();
}
frame = requestAnimationFrame(loop);

window.__stage = {
  handle, open, media, cues, queue, velodies, sig, streams, ghosts, pace,
  get V() { return V; }, get solids() { return solids?.state?.(); }, get letters() { return letters; }, get take() { return take; }, get lesson() { return lesson; }, get video() { return video; }, get frames() { return frames; },
};
window.__frames = () => frames;

const replay = Q.get('replay'); // a recorded stream instead of the server
if (replay) fetch(replay).then((r) => r.text()).then((s) => s.split('\n').filter(Boolean).forEach((l) => handle(JSON.parse(l))));
else connect();
const wish = Q.get('ask');
if (wish) ws.addEventListener('open', () => open({ ask: wish }), { once: true });
Promise.all([engine, alphabet]).then(() => requestAnimationFrame((ts) => {
  pace.to(0); // opening the graphics was slow, the phone need not be
  pace.resume(ts);
  tell({ type: 'ready' });
  tell({ type: 'ink', color: paint.ink });
}));
