// The queue: the sub-tasks of his agent that wait for their turn or run, as pills beside the sign, above whatever the screen shows, a song included (that is when he
// wonders what became of his words: 2026-12-25, five were made within 107 seconds and nothing on the screen said so). The gateway names them (backend/actions.py,
// queue_of) and sends the whole list each time; nothing here is written by a model. The one that waits for him comes first. What does not fit is counted.
// It tells nothing back: to ask about a job he speaks, as he does about everything on the stage.

import { el } from './cards.js';

const WORDS = { ask: '누르기', askShort: '눌러', run: '하는 중', wait: '대기' };
const GIVES = [[], ['q-squeeze'], ['q-squeeze', 'q-tight'], ['q-squeeze', 'q-tight', 'q-brief'], ['q-squeeze', 'q-tight', 'q-plain']]; // what the pills may give when the row is narrow, the least wanted first, as in cards.css

/** A small lock: the job reads his mail or calendar. */
function lock() {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  for (const [name, value] of Object.entries({ viewBox: '0 0 10 12', width: '9', height: '11', 'aria-hidden': 'true' })) svg.setAttribute(name, value);
  const shackle = document.createElementNS(ns, 'path');
  for (const [name, value] of Object.entries({ d: 'M2.5 5.2V3.5a2.5 2.5 0 0 1 5 0v1.7', fill: 'none', stroke: 'currentColor', 'stroke-width': '1.6' })) shackle.setAttribute(name, value);
  const body = document.createElementNS(ns, 'rect');
  for (const [name, value] of Object.entries({ x: '1', y: '5.2', width: '8', height: '6', rx: '1.6', fill: 'currentColor' })) body.setAttribute(name, value);
  svg.append(shackle, body);
  return svg;
}

/** A pill: its words, and by its look whether it runs, waits for its turn or waits for him. A look alone is not enough to tell them apart, so the two that
 *  wait say so. */
function pill(j) {
  const p = el('span', `q-pill q-${j.s}${j.p ? ' q-private' : ''}`, el('i'), j.s === 'wait' || j.s === 'ask' ? el('b', '', WORDS[j.s]) : null, j.s === 'ask' ? el('b', 'q-short', WORDS.askShort) : null,
    j.p ? lock() : null, el('span', '', j.t || WORDS[j.s]));
  p.title = `${WORDS[j.s]}: ${j.t}`;
  p.dataset.s = j.s;
  return p;
}

export class Queue {
  constructor({ change } = {}) {
    this.change = change; // the row has pills or none any more: what is drawn from now on is measured again
    this.row = document.getElementById('queue');
    this.pills = [];
    this.moreText = el('span');
    this.more = el('span', 'q-pill q-more', this.moreText);
    if (document.getElementById('sign')) new ResizeObserver(() => this.place()).observe(document.getElementById('sign')); // its words change, and so the room
    new ResizeObserver(() => this.place()).observe(document.getElementById('cards')); // on a wide screen its column comes first
    addEventListener('resize', () => this.place());
  }

  /** The whole list, as the gateway knows it now. */
  take(jobs) {
    const had = this.pills.length > 0;
    this.pills = (Array.isArray(jobs) ? jobs : []).map(pill);
    this.row.replaceChildren(...(this.pills.length ? [...this.pills, this.more] : []));
    if (had !== this.pills.length > 0) this.change?.();
    this.place();
  }

  /** The row lies between the sign and the edge of the screen. On a wide screen the column of the cards, and that of a question, come first. */
  place() {
    const row = this.row;
    if (!this.pills.length) return;
    const W = innerWidth;
    let left = (document.getElementById('sign')?.getBoundingClientRect().right ?? 6) + 14; // a big screen has no sign; a wider gap than between pills: the sign is no pill
    let right = 6;
    if (W > innerHeight) {
      const band = document.getElementById('cards').getBoundingClientRect();
      if (band.height && band.left < W / 2) left = Math.max(left, band.right + 8);
      else if (band.height) right = W - band.left + 8;
      const card = document.getElementById('question');
      if (!card.hidden && document.body.classList.contains('asked-side')) right = Math.max(right, W - card.getBoundingClientRect().left + 8);
    }
    Object.assign(row.style, { left: `${Math.round(left)}px`, right: `${Math.round(right)}px` });
    this.fit();
  }

  /** Everything is laid out in the open and measured; then what does not fit from the first goes, and one pill stands for it: how many, and what they are when
   *  they are all of one kind ("대기 3개"), dressed as that kind. No kind vanishes while the pills have something to give (``GIVES``): the word of the one that
   *  waits for its turn goes before their air, which goes before the word of the one that waits for him (shortened, then lost), which goes before some of the label. */
  fit() {
    const row = this.row;
    if (!this.pills.length) return;
    const kinds = [...new Set(this.pills.map((p) => p.dataset.s))].length;
    const lays = (n, give, whole = true) => { // the first ``n`` pills and one for the rest, giving ``give``: whether they fit in the row, every label whole
      for (const c of GIVES.flat()) row.classList.toggle(c, give.includes(c));
      this.show(n);
      const right = row.getBoundingClientRect().right;
      return [...row.children].every((c) => {
        if (c.hidden) return true;
        const label = c.lastElementChild;
        return c.getBoundingClientRect().right <= right + 0.5 && (!whole || label.scrollWidth <= label.clientWidth + 1);
      });
    };
    let n = this.pills.length;
    while (n > 1 && !lays(n, GIVES[0])) n -= 1;
    if (n < kinds) for (const give of GIVES.slice(1)) if (lays(kinds, give)) return; // left that way: one of each kind
    lays(n, n === 1 ? GIVES.at(-1) : GIVES[0], false); // nothing left to give: what does not fit goes after all; one that is alone gives words too
  }

  /** ``n`` pills from the first, and one that stands for the rest: how many they are, and their kind when they share one (it is then dressed as that kind). */
  show(n) {
    const hidden = this.pills.slice(n);
    const state = hidden.length && hidden.every((p) => p.dataset.s === hidden[0].dataset.s) ? hidden[0].dataset.s : '';
    this.pills.forEach((p, at) => { p.hidden = at >= n; });
    this.more.hidden = !hidden.length;
    this.more.className = `q-pill q-more${state ? ` q-${state}` : ''}`;
    this.moreText.textContent = state ? `${WORDS[state]} ${hidden.length}개` : `+${hidden.length}`;
  }
}
