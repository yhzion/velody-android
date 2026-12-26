// The stage's own judgement of what this phone can carry right now. It watches the time between frames; when they come late
// it takes something away within half a second, in a fixed order, and gives it back after a few good seconds, one thing at a
// time and never in the middle of a line. What was too much a moment ago is tried again only much later.
// Words, their moments and the clock of the music are not in the list: they are never taken.

/** What each step has. Of the space of a song: `points`, how much of its surface's width is really drawn; `mirror`: wet floors show what stands on them;
 *  `motes`: what floats in the air. `glow`: fine relief of matter, filters and blending; `drift`: what an answer moves
 *  endlessly goes on moving; `fine`: pixels of Velody's body per CSS pixel; `rate`: one full simulation every so many frames.
 *  In a song she fills the intervening poses from the dance keys. */
export const STEPS = [
  { points: 1, mirror: true, motes: 1, glow: true, drift: true, fine: 2, rate: 1 },
  { points: 0.9, mirror: true, motes: 1, glow: true, drift: true, fine: 2, rate: 1 },
  { points: 0.8, mirror: true, motes: 0.7, glow: true, drift: true, fine: 2, rate: 1 },
  { points: 0.72, mirror: true, motes: 0.5, glow: false, drift: true, fine: 2, rate: 1 },
  { points: 0.66, mirror: false, motes: 0.4, glow: false, drift: false, fine: 2, rate: 1 },
  { points: 0.58, mirror: false, motes: 0.2, glow: false, drift: false, fine: 1.25, rate: 1 },
  { points: 0.5, mirror: false, motes: 0, glow: false, drift: false, fine: 1.25, rate: 2 },
];
export const MIDDLE = 3; // where every song begins

const FRAME = 1000 / 60; // no more frames than this bring anything
const HOT = 1000 / 30; // a song on a hot phone: half of everything, the page's own work and what the screen is sent to as well, and evenly
const SLOWEST = 1000 / 48;
const WINDOW = 500; // ms: frames that are late one after another are overload, and something goes at once
const SETTLING = 300; // what has just been taken away needs this long to be felt
const GOOD = 5000; // ms without overload before something comes back
const PROBE = 10000; // overload so soon after something came back: it was that
const AGAIN = 20000; // then it is not tried again for this long, and longer each time
const LONGEST = 160000;
const SPAN = 8000; // ms over which scattered late frames are counted: in less, chance decides
const SHARE = 0.06; // more of them than this is too many

const clampWait = (wait) => Math.min(LONGEST, Math.max(AGAIN, wait * 2));

export class Pace {
  constructor(now = 0) {
    this.step = 0;
    this.heat = 0; // the least step the warmth of the phone allows
    this.hot = false; // whether songs are drawn at half the pace
    this.raw = []; // the last intervals of the screen itself
    this.quick = FRAME; // what they are
    this.beat = FRAME;
    this.start(now, 0);
  }

  get has() {
    return STEPS[this.step];
  }

  /** A new beginning: what happened before, a page being opened or an answer being set, says nothing about what comes. */
  start(now, step = MIDDLE) {
    this.step = Math.max(this.heat, step);
    this.late = []; // [when, frames missed]
    this.deaf = 0;
    this.calm = now; // since when there was no overload
    this.wait = GOOD;
    this.rose = -Infinity;
    this.span = { from: now, frames: 0, late: 0 };
    this.trial = null; // steps taken away because of scattered late frames: did it help?
    this.proven = true; // the step has been borne for a whole span
    this.back = null; // where to return to when it did not
    this.bear = SHARE;
    this.begin();
  }

  /** Starts the account of a song. */
  begin() {
    this.count = { frames: 0, late: 0, own: 0, over33: 0, gaps: new Uint32Array(251), at: STEPS.map(() => 0), slow: 0, low: this.step, high: this.step, drops: 0, rises: 0, worst: [] };
  }

  /** Whether the stage draws on this tick of the screen: at 120 a second every other one is let go, and more while a `song` plays on a hot phone. */
  due(ts, song = false) {
    const gap = ts - (this.tick ?? ts - FRAME);
    this.tick = ts;
    if (gap > 2 && gap < 60) {
      this.raw.push(gap);
      if (this.raw.length === 40) {
        this.quick = this.raw.sort((a, b) => a - b)[8];
        this.raw = [];
      }
    }
    const aim = song && this.hot ? HOT : FRAME;
    this.beat = Math.min(Math.max(SLOWEST, aim), this.quick * Math.max(1, Math.floor((aim + 1) / this.quick))); // a page that is always late must not take that for the screen's pace
    return this.drawn === undefined || ts - this.drawn > this.beat - 3;
  }

  /** One drawn frame. Returns true when the step has changed. `busy`: ms the page's own thread was taken since the last one;
   *  `what` tells what it did. */
  frame(ts, busy = 0, what = '') {
    const gap = Math.min(ts - (this.drawn ?? ts), 1000);
    this.drawn = ts;
    const missed = Math.max(0, Math.round(gap / this.beat) - 1);
    const c = this.count;
    c.frames++;
    c.at[this.step]++;
    if (this.beat > SLOWEST) c.slow++;
    if (gap > 33) c.over33++;
    c.gaps[Math.min(250, Math.round(gap))]++;
    this.span.frames++;
    if (missed) {
      c.late++;
      if (busy > this.beat) c.own++;
      this.span.late++;
      c.worst.push([Math.round(gap), what, Math.round(busy)]);
      if (c.worst.length > 40) c.worst = this.worst(20);
      this.late.push([ts, missed]);
    }
    while (this.late.length && ts - this.late[0][0] > WINDOW) this.late.shift();
    // One long frame is a hitch that no effect is to blame for; a third of half a second missing is more than the phone can carry.
    const n = this.late.length;
    const sum = this.late.reduce((a, [, k]) => a + k, 0);
    const most = this.late.reduce((a, [, k]) => a + Math.min(k, 3), 0);
    if (ts >= this.deaf && n >= 2 && (most * this.beat >= WINDOW / 3 || sum * this.beat >= WINDOW * 0.66)) return this.sink(ts, sum >= n * 2 ? 2 : 1);
    return ts - this.span.from >= SPAN && this.weigh(ts);
  }

  sink(ts, by, sure = true) {
    if (sure && ts - this.rose < PROBE) this.wait = clampWait(this.wait);
    this.late = [];
    this.deaf = ts + SETTLING;
    this.calm = ts;
    this.trial = this.back = null;
    this.proven = true; // the lower step
    this.span = { from: ts, frames: 0, late: 0 };
    if (!this.to(this.step + by)) return false;
    this.count.drops++;
    return true;
  }

  /** Scattered late frames. When taking steps away does not make them fewer, down to the last, the effects are not their
   *  cause: all comes back, and as many late frames as there are anyway are borne from then on. */
  weigh(ts) {
    const share = this.span.late / this.span.frames;
    this.span = { from: ts, frames: 0, late: 0 };
    const { trial } = this;
    const least = this.step >= STEPS.length - 1;
    if (trial && share > trial.share * 0.7) {
      if (!least) {
        this.sink(ts, 2, false);
        this.trial = trial;
        return true;
      }
      this.trial = null;
      this.bear = Math.max(this.bear, Math.max(share, trial.share) * 1.3);
      this.back = trial.from;
      this.wait = GOOD;
      this.calm = ts - GOOD; // at the next opportunity
      this.proven = true;
      return false;
    }
    this.trial = null;
    if (trial?.fresh) this.wait = clampWait(this.wait); // it did help, and what went had only just come back
    if (share <= this.bear) this.proven = true;
    if (share <= this.bear || least) return false;
    const next = { share, from: this.step, fresh: ts - this.rose < 2 * SPAN };
    this.sink(ts, 1, false);
    this.trial = next;
    return true;
  }

  /** Whether something may come back, as soon as nobody is in the middle of a line. */
  ready(ts) {
    return this.step > this.heat && ts - this.calm >= this.wait && this.proven && !this.trial;
  }

  rise(ts) {
    if (!this.ready(ts)) return false;
    if (ts - this.rose > 2 * PROBE) this.wait = GOOD; // the last one was borne well
    this.calm = this.rose = ts;
    this.span = { from: ts, frames: 0, late: 0 };
    this.proven = false;
    this.count.rises++;
    const to = this.back ?? this.step - 1;
    this.back = null;
    return this.to(Math.min(to, this.step - 1));
  }

  /** No frame is missed while nobody looks. */
  resume(ts) {
    this.drawn = this.tick = undefined;
    this.late = [];
    this.span = { from: ts, frames: 0, late: 0 };
  }

  to(step) {
    const next = Math.min(STEPS.length - 1, Math.max(this.heat, step));
    if (next === this.step) return false;
    this.step = next;
    this.count.low = Math.max(this.count.low, next);
    this.count.high = Math.min(this.count.high, next);
    return true;
  }

  /** How warm the phone says it is (Android's thermal status; on the Fold 1 is a skin of 40 degrees, 2 of 42, 3 of 45). It takes the top away; the
   *  frames decide the rest. It begins long before the phone is hot, for a hot chip needs twice the time for the same picture. From 3 on songs have
   *  half the frames, until the phone is below 2 again: at the edge the pace would go to and fro. What that saves must not go into a richer picture
   *  (it did, and the phone stayed as hot), so the top steps stay away as well. */
  warm(status) {
    this.hot = status >= 3 || (this.hot && status === 2);
    this.heat = status >= 5 ? 5 : status >= 3 ? MIDDLE : status >= 2 ? 2 : status >= 1 ? 1 : 0;
    return this.to(this.step);
  }

  worst(n) {
    return [...this.count.worst].sort((a, b) => b[0] - a[0]).slice(0, n);
  }

  /** The account of a song. */
  report() {
    const { frames, late, own, gaps, at, slow, low, high, drops, rises } = this.count;
    let left = Math.ceil(frames * 0.01);
    let p99 = 250;
    while (p99 > 0 && (left -= gaps[p99]) > 0) p99--;
    const mostly = at.indexOf(Math.max(...at)); // the step most of the song was shown at
    const [all, least] = [STEPS[0], STEPS[mostly]];
    const without = [least.points < all.points && `${Math.round((1 - least.points) * 100)} % of the points across`, !least.mirror && 'mirrors', !least.glow && 'relief and glow', least.motes < all.motes && 'motes', least.fine < all.fine && 'fine body', least.rate > 1 && 'half of her simulation ticks'].filter(Boolean);
    return { without, frames, late, own, rises, mostly, at: at.map((n) => Math.round((100 * n) / Math.max(1, frames))), slow: Math.round((100 * slow) / Math.max(1, frames)), over33: this.count.over33, p99, step: this.step, low, high, drops, heat: this.heat, beat: Math.round(this.beat * 10) / 10, worst: this.worst(6) };
  }
}
