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
