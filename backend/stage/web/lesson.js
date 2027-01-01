// The board of a lesson. What happens on it in every step is worked out by the server (`acts`, see figures.draw); when it
// happens is told by her voice. The board after any step can be put up at once, so he can go back and forth in it.

const EASE = 'cubic-bezier(.45,.05,.25,1)';
const WEIGHT = { in: 1, out: 0.3, scene: 0.5, move: 2, fly: 5, run: 5, ride: 0, write: 0.4, pop: 0.3, tiles: 1.6 };
const LONGEST = { in: 1.3, out: 0.4, scene: 0.6, move: 1.8, fly: 5, run: 6, write: 0.5, pop: 0.3, tiles: 1.4 }; // s
const FILL = 0.92; // so much of a sentence is filled with what it speaks of

const way = ([x, y, degrees = 0]) => `translate(${x}px, ${y}px) rotate(${degrees}deg)`;
const HOME = way([0, 0]);
const path = (d) => `path("${d}")`;

export class Lesson {
  /** `cues` are the parts of the page it lives in: the board and the words. */
  constructor(acts, cues) {
    this.acts = new Map(Object.entries(acts).map(([n, list]) => [+n, list]));
    this.cues = cues;
    this.step = 0;
    this.timers = [];
    this.moving = [];
    this.log = []; // what came when, for whoever measures it
    this.ends = 0; // when the step that is told will be over
    this.over = false; // nothing more is said
  }

  all(select) {
    return this.cues().flatMap((c) => [...c.querySelectorAll(select)]);
  }

  /** What stands on the board at the end of a step. */
  after(step) {
    const parts = new Map();
    let scene = 0;
    for (const n of [...this.acts.keys()].sort((a, b) => a - b)) if (n <= step) for (const [what, id, more] of this.acts.get(n)) {
      if (what === 'scene') scene = id;
      else if (what === 'in' || what === 'out') parts.set(id, { ...parts.get(id), on: what === 'in' });
      else if (what === 'move' || what === 'fly') parts.set(id, { ...parts.get(id), way: more });
    }
    return { parts, scene };
  }

  /** Puts the board up as it is at the end of a step, without any movement. */
  put(step) {
    for (const t of this.timers) clearTimeout(t);
    for (const a of this.moving) a.cancel();
    this.timers = [];
    this.moving = [];
    const { parts, scene } = this.after(step);
    for (const g of this.all('[data-scene]')) g.style.display = +g.dataset.scene === scene ? '' : 'none';
    for (const g of this.all('[data-id]')) {
      const is = parts.get(g.dataset.id);
      g.style.display = is?.on ? '' : 'none';
      g.classList.remove('v-new');
      const tiles = g.dataset.in === 'tiles';
      g.style.transform = is?.way && !tiles ? way(is.way) : '';
      if (tiles) [...g.children].forEach((t, i) => (t.style.transform = is?.way ? way(is.way[i]) : ''));
    }
    this.point();
  }

  /** Every step that has been told stands there whole; nothing is pointed at. */
  rest(step = this.step) {
    this.over = true;
    this.put(step);
    for (const u of this.all('[data-line] .u')) u.classList.add('on');
  }

  /** She says a piece of a step: `from` to `to` are its characters, which sound `wait` s from now for `lasts` s; `whole` is how long all of the
   *  step takes, `marks` are the moments at which she names something in this piece and `names` those of the whole step, as far as they can be told. */
  say({ n, from, to, wait, lasts, whole, marks, names }) {
    if (!from && wait > 0 && this.all('figure[data-assembly]').length) {
      // The gateway queues the next clip while the previous one is still audible.
      this.later(wait, () => this.say({ n, from, to, wait: 0, lasts, whole, marks, names }));
      return;
    }
    this.over = false;
    if (!from || n !== this.step) {
      const before = Math.max(0, ...[...this.acts.keys()].filter((k) => k < n));
      this.put(before);
      this.step = n;
      this.words(n);
      this.later(wait, () => {
        for (const p of this.all('[data-line]')) p.style.visibility = +p.dataset.line === n ? 'visible' : 'hidden';
        this.log.push({ n, what: 'step', at: performance.now() });
      });
      this.play(this.acts.get(n) ?? [], wait, (whole || lasts) * FILL, names ?? []);
    }
    this.ends = performance.now() + (wait + whole - (from * lasts) / (to - from)) * 1000;
    const line = this.all(`[data-line="${n}"]`)[0];
    let at = 0;
    for (const u of line?.querySelectorAll('.u') ?? []) {
      if (at >= from && at < to) this.later(wait + ((at - from) / (to - from)) * lasts, () => u.classList.add('on'));
      at += u.textContent.length + 1;
    }
    for (const [seconds, name] of marks ?? []) this.later(wait + seconds, () => this.point(name));
    if (this.all('figure[data-assembly]').length) this.later(wait + lasts, () => this.point());
  }

  words(n) {
    for (const u of this.all(`[data-line="${n}"] .u`)) u.classList.remove('on');
  }

  /** One thing is spoken of: it is bright, what stands around it steps back. */
  point(name) {
    for (const figure of this.all('figure[data-assembly]')) figure.lessonPart = name;
    for (const g of this.all('[data-id]')) g.classList.toggle('v-lit', !!name && g.dataset.part === name);
    for (const c of this.cues()) c.classList.toggle('v-pointing', !!name);
    if (name) this.log.push({ n: this.step, what: name, at: performance.now() });
  }

  later(seconds, does) {
    if (seconds <= 0) does();
    else this.timers.push(setTimeout(does, seconds * 1000));
  }

  /** The acts of a step in their order, spread over its sentences. What she names comes when she names it. */
  play(acts, wait, seconds, names) {
    const kind = ([what, id]) => (what !== 'in' ? what : { write: 'write', pop: 'pop', tiles: 'tiles' }[this.part(id)?.dataset.in] ?? 'in');
    const together = (i) => /run|ride/.test(acts[i][0]) && i > 0 && /run|ride/.test(acts[i - 1][0]); // all that hangs on a point runs with it
    const weights = acts.map((a, i) => (together(i) ? 0 : WEIGHT[kind(a)]));
    const anchors = [[0, 0]]; // [act, second], both rising
    acts.forEach((a, i) => {
      const at = names.find(([s, name]) => /in|move|fly/.test(a[0]) && name === this.part(a[1])?.dataset.part && s < seconds)?.[0];
      if (at > anchors.at(-1)[1] && i > anchors.at(-1)[0]) anchors.push([i, at]);
    });
    anchors.push([acts.length, seconds]);
    for (let s = 1; s < anchors.length; s++) {
      const [[a, from], [b, to]] = [anchors[s - 1], anchors[s]];
      const total = weights.slice(a, b).reduce((x, y) => x + y, 0) || 1;
      let start = from;
      let share = 0;
      for (let i = a; i < b; i++) {
        if (!together(i)) [start, share] = [start + share, ((to - from) * weights[i]) / total];
        const lasts = Math.min(LONGEST[kind(acts[i])] || LONGEST.run, Math.max(share, 0.28));
        this.later(wait + start, () => this.act(acts[i], lasts));
      }
    }
  }

  part(id) {
    return this.all(`[data-id="${CSS.escape(id)}"]`)[0];
  }

  move(el, frames, lasts, delay = 0, easing = EASE) {
    const a = el.animate(frames, { duration: lasts * 1000, delay: delay * 1000, easing, fill: 'backwards' });
    this.moving.push(a);
    return a;
  }

  act([what, id, more], lasts) {
    if (what === 'scene') {
      for (const g of this.all('[data-scene]')) {
        const here = +g.dataset.scene === id;
        if (!here && g.style.display !== 'none') this.move(g, [{ opacity: 1 }, { opacity: 0 }], 0.35).finished.then(() => (g.style.display = 'none'), () => {});
        else if (here) g.style.display = '';
      }
      return;
    }
    const g = this.part(id);
    if (!g) return;
    if (what === 'in') this.enter(g, lasts);
    else if (what === 'out') this.move(g, [{ opacity: 1 }, { opacity: 0 }], lasts).finished.then(() => (g.style.display = 'none'), () => {});
    else if (what === 'move') {
      this.move(g, [{ transform: g.style.transform || HOME }, { transform: way(more) }], lasts);
      g.style.transform = way(more);
    } else if (what === 'fly') {
      const tiles = [...g.children];
      const each = Math.min(0.9, lasts * 0.4);
      tiles.forEach((t, i) => {
        this.move(t, [{ transform: t.style.transform || HOME }, { transform: way(more[i]) }], each, ((lasts - each) * i) / Math.max(1, tiles.length - 1));
        t.style.transform = way(more[i]);
      });
    } else if (what === 'ride') this.move(g, more.map((p) => ({ transform: way(p) })), lasts, 0, 'linear');
    else if (what === 'run') {
      if (g.dataset.in === 'pop') {
        const at = more.map((d) => d.slice(1).split(' ').map(Number));
        this.move(g, at.map(([x, y]) => ({ transform: way([x - at[0][0], y - at[0][1]]) })), lasts, 0, 'linear');
      } else for (const p of g.children) this.move(p, more.map((d) => ({ d: path(d) })), lasts, 0, 'linear');
    }
  }

  /** How something comes: written, unfolded out of its first side, or drawn along its line. */
  enter(g, lasts) {
    g.style.display = '';
    g.classList.add('v-new');
    const [how, ...rest] = (g.dataset.in ?? '').split(' ');
    if (how === 'write') this.move(g, [{ clipPath: 'inset(-20% 100% -20% 0)' }, { clipPath: 'inset(-20% 0 -20% 0)' }], lasts, 0, 'linear');
    else if (how === 'pop') this.move(g, [{ transform: 'scale(0)' }, { transform: 'scale(1)' }], lasts);
    else if (how === 'tiles') [...g.children].forEach((t, i) => this.move(t, [{ opacity: 0, transform: 'scale(.4)' }, { opacity: 1, transform: 'scale(1)' }], 0.3, ((lasts - 0.3) * i) / g.children.length));
    else {
      const lines = [...g.children].filter((p) => p.localName === 'path' && !p.classList.contains('area'));
      const areas = g.querySelectorAll('.area');
      if (how === 'unfold') for (const p of [...lines, ...areas]) this.move(p, [{ d: path(rest.join(' ')) }, { d: path(p.getAttribute('d').replace(/Z$/, '')) }], lasts);
      else {
        lines.forEach((p, i) => {
          if (p.hasAttribute('stroke-dasharray')) return this.move(p, [{ opacity: 0 }, { opacity: 1 }], lasts);
          const length = p.getTotalLength();
          this.move(p, [{ strokeDasharray: `0 ${length + 9}` }, { strokeDasharray: `${length + 9} 0` }], lasts / lines.length, (lasts * i) / lines.length);
        });
        for (const p of areas) this.move(p, [{ opacity: 0 }, { opacity: 1 }], 0.4, lasts * 0.7);
      }
      for (const t of g.querySelectorAll('text')) this.move(t, [{ opacity: 0 }, { opacity: 1 }], 0.3, lasts * 0.4);
    }
  }
}
