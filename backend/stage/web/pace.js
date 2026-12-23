// The stage's own judgement of what this phone can carry right now. It watches the time between frames; when they come late
// it takes something away within half a second, in a fixed order, and gives it back after a long calm, one thing at a time.
// Words, their moments and the clock of the music are not in the list: they are never taken.

/** What each step has. `each`, `all`: painted ornaments of a song in one cue and on the whole screen; `solid`: 3D things in a song turn, instead of
 *  their picture; `glow`: filters and
 *  blending; `drift`: the worlds move with the music; `fine`: pixels of Velody's body per CSS pixel; `rate`: of her frames one in so many. */
export const STEPS = [
  { each: 4, all: 7, solid: true, glow: true, drift: true, fine: 2, rate: 1 },
  { each: 3, all: 5, solid: true, glow: true, drift: true, fine: 2, rate: 1 },
  { each: 3, all: 3, solid: true, glow: true, drift: true, fine: 2, rate: 1 },
  { each: 2, all: 2, glow: false, drift: true, fine: 2, rate: 1 },
  { each: 1, all: 1, glow: false, drift: false, fine: 2, rate: 1 },
  { each: 1, all: 1, glow: false, drift: false, fine: 1.25, rate: 1 },
  { each: 1, all: 1, glow: false, drift: false, fine: 1.25, rate: 2 },
];
export const MIDDLE = 3; // where every song begins

const FRAME = 1000 / 60; // no more frames than this bring anything
const WINDOW = 500; // ms in which lateness is added up
const PATIENCE = 2; // frames missed in it before something goes
const SETTLING = 300; // what has just been taken away needs this long to be felt
const CALM = 20000; // before anything comes back
const LONGEST = 160000;

export class Pace {
  constructor(now = 0) {
    this.step = 0;
    this.heat = 0; // the least step the warmth of the phone allows
    this.raw = []; // the last intervals of the screen itself
    this.beat = FRAME;
    this.late = []; // [when, frames missed]
    this.deaf = 0;
    this.calm = now;
    this.wait = CALM;
    this.rose = -Infinity;
    this.begin();
  }

  get has() {
    return STEPS[this.step];
  }

  /** Starts the account of a song. */
  begin() {
    this.count = { frames: 0, late: 0, gaps: new Uint32Array(251), low: this.step, high: this.step, drops: 0, worst: [] };
  }

  /** Whether the stage draws on this tick of the screen: at 120 a second every other one is let go. */
  due(ts) {
    const gap = ts - (this.tick ?? ts - FRAME);
    this.tick = ts;
    if (gap > 2 && gap < 60) {
      this.raw.push(gap);
      if (this.raw.length === 40) {
        const quick = this.raw.sort((a, b) => a - b)[8];
        this.beat = quick * Math.max(1, Math.floor((FRAME + 1) / quick));
        this.raw = [];
      }
    }
    return this.drawn === undefined || ts - this.drawn > this.beat - 3;
  }

  /** One drawn frame. Returns true when the step has changed. `what` tells what was done in the frame before. */
  frame(ts, what = '') {
    const gap = Math.min(ts - (this.drawn ?? ts), 1000);
    this.drawn = ts;
    const missed = Math.max(0, Math.round(gap / this.beat) - 1);
    const c = this.count;
    c.frames++;
    c.gaps[Math.min(250, Math.round(gap))]++;
    if (missed) {
      c.late++;
      c.worst.push([Math.round(gap), what]);
      if (c.worst.length > 40) c.worst = this.worst(20);
      this.calm = Math.min(ts, this.calm + missed * 3000);
      this.late.push([ts, missed]);
    }
    while (this.late.length && ts - this.late[0][0] > WINDOW) this.late.shift();
    const sum = this.late.reduce((s, [, n]) => s + n, 0);
    if (sum >= PATIENCE && ts >= this.deaf && this.step < STEPS.length - 1) {
      if (ts - this.rose < CALM) this.wait = Math.min(LONGEST, this.wait * 2); // it was too much a moment ago already
      this.late = [];
      this.deaf = ts + SETTLING;
      this.calm = ts;
      c.drops++;
      return this.to(this.step + (sum >= 8 ? 2 : 1));
    }
    return false;
  }

  /** Something may come back: only called between two lines. */
  rise(ts) {
    if (ts - this.calm < this.wait || this.step <= this.heat) return false;
    this.calm = this.rose = ts;
    return this.to(this.step - 1);
  }

  /** No frame is missed while nobody looks. */
  resume(ts) {
    this.drawn = this.tick = undefined;
    this.late = [];
    this.calm = Math.max(this.calm, ts - this.wait / 2);
  }

  to(step) {
    const next = Math.min(STEPS.length - 1, Math.max(this.heat, step));
    if (next === this.step) return false;
    this.step = next;
    this.count.low = Math.max(this.count.low, next);
    this.count.high = Math.min(this.count.high, next);
    return true;
  }

  /** How warm the phone says it is (Android's thermal status, 3 is severe). */
  warm(status) {
    this.heat = status >= 4 ? 5 : status >= 3 ? MIDDLE : status >= 2 ? 1 : 0;
    return this.to(this.step);
  }

  worst(n) {
    return [...this.count.worst].sort((a, b) => b[0] - a[0]).slice(0, n);
  }

  /** The account of a song. */
  report() {
    const { frames, late, gaps, low, high, drops } = this.count;
    let left = Math.ceil(frames * 0.01);
    let p99 = 250;
    while (p99 > 0 && (left -= gaps[p99]) > 0) p99--;
    const [all, least] = [STEPS[0], STEPS[low]];
    const without = [least.all < all.all && `${all.all - least.all} of ${all.all} ornaments`, !least.solid && 'turning 3D things', !least.glow && 'glow', !least.drift && 'moving worlds', least.fine < all.fine && 'fine body', least.rate > 1 && 'half of her frames'].filter(Boolean);
    return { without, frames, late, over33: gaps.slice(35).reduce((a, b) => a + b, 0), p99, step: this.step, low, high, drops, heat: this.heat, beat: Math.round(this.beat * 10) / 10, worst: this.worst(6) };
  }
}
