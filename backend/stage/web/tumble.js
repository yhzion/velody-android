// The world in which letters fall, stack, push and are blown about. It is worked out by core.wasm (source: ../core); this gives its
// memory names. Units are CSS pixels and seconds, y grows downwards. One tick is 1/60 s and depends on nothing but the tick
// before and on what was put in, so the same song gives the same heap.
export const TICK = 1 / 60;
export const MOST = 72; // bodies at once
const HULLS = 3; // of a body
const CORNERS = 8; // of a hull
const COLUMNS = ['x', 'y', 'a', 'vx', 'vy', 'w', 'im', 'ii', 'reach', 'bounce', 'grip', 'drag', 'gx', 'gy', 'wx', 'wy', 'px', 'py', 'pull', 'level', 'still', 'used', 'tie', 'tieLength', 'hulls'];

let module = null;
/** Must have come before the first world is made. */
export const ready = (source = fetch(new URL('core.wasm', import.meta.url)).then((r) => r.arrayBuffer())) => Promise.resolve(source).then((b) => WebAssembly.compile(b)).then((m) => (module = m));

export class Tumble {
  constructor() {
    this.core = new WebAssembly.Instance(module, {}).exports; // every world has a memory of its own
    const { memory, column } = this.core;
    const at = (k, n) => new Float64Array(memory.buffer, column(k), n);
    COLUMNS.forEach((name, k) => (this[name] = at(k, MOST)));
    this.edges = at(25, 4);
    const [boxes, balls] = [at(26, 24 * 6), at(27, 16 * 5)];
    this.boxes = { n: 0, ...Object.fromEntries(['x', 'y', 'w', 'h', 'vx', 'vy'].map((c, k) => [c, boxes.subarray(k * 24, k * 24 + 24)])) };
    this.balls = { n: 0, ...Object.fromEntries(['x', 'y', 'r', 'vx', 'vy'].map((c, k) => [c, balls.subarray(k * 16, k * 16 + 16)])) };
    this.shape = at(28, HULLS * CORNERS * 2);
    this.corners = at(29, HULLS);
    this.clear();
  }

  clear() {
    this.core.clear();
    this.bounds(...(this.limits ?? [NaN, NaN, NaN, NaN]));
  }

  /** Where the world ends; NaN on a side that is open. */
  bounds(floor, top, left, right) {
    this.limits = [floor, top, left, right];
    this.edges.set(this.limits);
  }

  /** A new body from hulls, flat lists of corners around its middle. Returns its number, or -1 when there is no room. */
  add(hulls, x, y, a, { density = 1, bounce = 0.2, grip = 0.5, drag = 0.1, g = [0, 2400], wind = [0, 0], pull = null, level = Infinity } = {}) {
    const n = Math.min(HULLS, hulls.length);
    for (let h = 0; h < n; h++) {
      const s = hulls[h];
      this.corners[h] = Math.min(CORNERS, s.length >> 1);
      for (let k = 0; k < this.corners[h] * 2; k++) this.shape[h * CORNERS * 2 + k] = s[k];
    }
    const i = this.core.add(n, x, y, a, density);
    if (i < 0) return i;
    [this.bounce[i], this.grip[i], this.drag[i], this.level[i]] = [bounce, grip, drag, level];
    [this.gx[i], this.gy[i], this.wx[i], this.wy[i]] = [...g, ...wind];
    if (pull) [this.px[i], this.py[i], this.pull[i]] = pull;
    return i;
  }

  remove(i) {
    this.used[i] = 0;
    for (let k = 0; k < MOST; k++) if (this.tie[k] === i) this.tie[k] = -1;
  }

  wake(i) {
    this.still[i] = 0;
  }

  /** A blow in one point: everything near is thrown away from it, and along (dx, dy). */
  shock(x, y, radius, power, dx = 0, dy = 0) {
    this.core.shock(x, y, radius, power, dx, dy);
  }

  /** One tick; `tick` is its number in the song. */
  step(tick) {
    this.core.step(this.boxes.n, this.balls.n, tick);
  }
}
