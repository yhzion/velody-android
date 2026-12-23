// Reads a cue of the letters, an element, into plain data: the only part of them that knows the page.
import { points } from './signs.js';

const PHASES = ['in', 'hold', 'out'];

/** {font, matter, place, set, align, path, color, in, hold, out, words: [{text, size, turn, at, as, color, in, hold, out}], rows} */
export function spell(el) {
  const words = [];
  const rows = [[]];
  const walk = (node, how) => {
    for (const n of node.childNodes) {
      if (n.nodeType === 3) {
        for (const part of n.textContent.split(/(\s+)/)) {
          if (!part) continue;
          if (!part.trim()) how.open = null;
          else if (how.open) how.open.text += part;
          else {
            how.open = { text: part, ...how.has };
            rows.at(-1).push(words.push(how.open) - 1);
          }
        }
      } else if (n.localName === 'br') {
        if (rows.at(-1).length) rows.push([]);
        how.open = null;
      } else if (n.nodeType === 1) {
        const first = words.length;
        walk(n, { open: null, has: { ...how.has, ...ownOf(n) } });
        for (let k = first; k < words.length - 1; k++) delete words[k].as; // several words become one drawing, not one each
        how.open = null;
      }
    }
  };
  walk(el, { open: null, has: {} });
  const d = el.getAttribute('path');
  return {
    words, rows: rows.length > 1 ? rows.filter((r) => r.length) : null, font: el.getAttribute('font'), matter: el.getAttribute('matter'), place: el.getAttribute('place'), set: el.getAttribute('set'),
    align: (el.getAttribute('align') ?? 'center center').split(/\s+/), path: d ? points(d, 14)?.flat() ?? null : null, color: colorOf(el.getAttribute('color')),
    ...Object.fromEntries(PHASES.map((p) => [p, el.getAttribute(p) ?? ''])),
  };
}

const colorOf = (c) => {
  const [, n] = /^(?:c|var\(--c)?([1-5])\)?$/.exec(c?.trim() ?? '') ?? [];
  if (n) return Number(n);
  const m = /^#([0-9a-f]{6})$/i.exec(c?.trim() ?? '');
  return m ? [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16) / 255) : undefined;
};

/** What a cue says about one of its words. */
function ownOf(el) {
  const has = {};
  const n = (name) => parseFloat(el.getAttribute(name));
  if (Number.isFinite(n('size'))) has.size = n('size');
  if (Number.isFinite(n('turn'))) has.turn = (Math.max(-14, Math.min(14, n('turn'))) * Math.PI) / 180;
  const at = (el.getAttribute('at') ?? '').split(/[\s,]+/).map(Number);
  if (at.length === 2 && at.every(Number.isFinite)) has.at = at;
  for (const p of PHASES) if (el.hasAttribute(p)) has[p] = el.getAttribute(p);
  if (el.hasAttribute('as')) has.as = el.getAttribute('as');
  if (el.hasAttribute('color')) has.color = colorOf(el.getAttribute('color'));
  return has;
}

/** When each word and syllable of a line is sung. */
export function sungAt(line, next, words, until) {
  const all = words.map((w) => [...w].length);
  const over = line.end ?? next?.t ?? line.t + 4;
  let chars = line.chars;
  const n = all.reduce((a, b) => a + b, 0);
  if (!chars || chars.length !== n) { // not measured, or written in another way: evenly
    const spread = Math.min((over - line.t) * 0.8, 0.22 * n);
    chars = Array.from({ length: n }, (_, k) => line.t + (spread * k) / n);
  }
  until = Math.min(until, over + 1.2, next ? Math.max(next.t - 0.1, chars.at(-1) + 0.2) : Infinity);
  let k = 0;
  const out = all.map((size, i) => {
    const own = chars.slice(k, k + size);
    k += size;
    return { t: own[0], end: Math.min(chars[k] ?? Math.min(over, until), own.at(-1) + (i === all.length - 1 ? 9 : 0.7)), chars: own };
  });
  return { words: out, until };
}
/** Words that nobody sings come one after another. */
export function shownAt(from, words, until) {
  let at = from + 0.5;
  return { until: Number.isFinite(until) ? until : from + 3600, words: words.map((w) => {
    const t = at;
    at += 0.12 + 0.03 * [...w].length;
    return { t, end: at, chars: [...w].map((_, i) => t + i * 0.03) };
  }) };
}
