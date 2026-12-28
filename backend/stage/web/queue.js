// The queue: the sub-tasks of his agent that wait for their turn or run, as pills beside the sign, above whatever the screen shows, a song included (that is when he
// wonders what became of his words: 2026-12-25, five were made within 107 seconds and nothing on the screen said so). The gateway names them (backend/actions.py,
// queue_of) and sends the whole list each time; nothing here is written by a model. The one that waits for him comes first. What does not fit is counted.
// A pill that has something to do (`do`: the changes of the app that he has to decide) is a button; the rest tell nothing back: to ask about a job he speaks.

import { el } from './cards.js';
import { GIVES, plans } from './fit.js';

const WORDS = { ask: 'Tap here', askShort: 'Tap', run: 'Running', wait: 'Waiting' };
const GIVEN = [...new Set(GIVES.flat())];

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
function pill(j, send) {
  const p = el(j.do && send ? 'button' : 'span', `q-pill q-${j.s}`, el('i'), !j.do && (j.s === 'wait' || j.s === 'ask') ? el('b', '', WORDS[j.s]) : null, !j.do && j.s === 'ask' ? el('b', 'q-short', WORDS.askShort) : null,
    j.p ? lock() : null, el('span', '', j.t || WORDS[j.s]));
  p.title = j.do ? j.t : `${WORDS[j.s]}: ${j.t}`;
  p.dataset.s = j.s;
  if (j.do && send) {
    p.type = 'button';
    p.addEventListener('click', () => send({ type: 'support', do: j.do, value: '0' }));
  }
  return p;
}

export class Queue {
  constructor({ change, send } = {}) {
    Object.assign(this, { change, send, told: '' }); // `change`: the row has pills or none any more: what is drawn from now on is measured again
    this.row = document.getElementById('queue');
    this.pills = [];
    this.moreText = el('span');
    this.more = el('span', 'q-pill q-more', this.moreText);
    const resize = new ResizeObserver(() => this.place());
    for (const id of ['sign', 'onair']) {
      const neighbor = document.getElementById(id);
      if (neighbor) resize.observe(neighbor);
    }
    addEventListener('resize', () => this.place());
  }

  /** The whole list, as the gateway knows it now. */
  take(jobs) {
    if (this.told === JSON.stringify(jobs)) return; // told again: a finger may lie on one of them
    this.told = JSON.stringify(jobs);
    const had = this.pills.length > 0;
    this.pills = (Array.isArray(jobs) ? jobs : []).map((j) => pill(j, this.send));
    this.row.replaceChildren(...(this.pills.length ? [...this.pills, this.more] : []));
    if (had !== this.pills.length > 0) this.change?.();
    this.place();
  }

  /** Give the signs their room when they share a row: the one of Conversation support at the left, "Cast" and the Archive at the right. */
  place() {
    const row = this.row;
    if (!this.pills.length) return;
    const top = row.getBoundingClientRect().top;
    const beside = (id) => {
      const at = document.getElementById(id)?.getBoundingClientRect();
      return at?.width && at.bottom > top ? at : null; // none on a big screen, none when hidden, none above a row of its own
    };
    const sign = beside('sign');
    const right = Math.max(6, ...['onair', 'kept'].map(beside).map((at) => (at ? innerWidth - at.left + 8 : 0)));
    Object.assign(row.style, { left: `${Math.round(sign ? sign.right + 14 : 6)}px`, right: `${Math.round(right)}px` });
    this.fit();
  }

  /** Everything is laid out as it is tried and measured; the first layout that fits is left (``fit.js`` says which are tried, the most wanted first). What does
   *  not fit from the first goes, and one pill stands for it: how many, and what they are when they are all of one kind ("Waiting: 3"), dressed as that kind. */
  fit() {
    if (!this.pills.length) return;
    const row = this.row;
    const kinds = new Set(this.pills.map((p) => p.dataset.s)).size;
    const lays = (n, give, whole) => { // the first ``n`` pills and one for the rest, giving ``GIVES[give]``: whether they fit in the row, every label whole
      for (const c of GIVEN) row.classList.toggle(c, GIVES[give].includes(c));
      this.show(n);
      const right = row.getBoundingClientRect().right;
      return [...row.children].every((c) => {
        if (c.hidden) return true;
        const label = c.lastElementChild;
        return c.getBoundingClientRect().right <= right + 0.5 && (!whole || label.scrollWidth <= label.clientWidth + 1);
      });
    };
    for (const plan of plans(this.pills.length, kinds)) if (lays(...plan)) return; // when even the last one does not fit, it is left all the same
  }

  /** ``n`` pills from the first, and one that stands for the rest: how many they are, and their kind when they share one (it is then dressed as that kind). */
  show(n) {
    const hidden = this.pills.slice(n);
    const state = hidden.length && hidden.every((p) => p.dataset.s === hidden[0].dataset.s) ? hidden[0].dataset.s : '';
    this.pills.forEach((p, at) => { p.hidden = at >= n; });
    this.more.hidden = !hidden.length;
    this.more.className = `q-pill q-more${state ? ` q-${state}` : ''}`;
    this.moreText.textContent = state ? `${WORDS[state]}: ${hidden.length}` : `+${hidden.length}`;
  }
}
