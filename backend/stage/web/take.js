// A song as one take: the page's side of it. It gathers what the server tells of the song (its measurements, the description of its scenes, its
// lines, its pictures), lays the way through them (way.js), has them built beside the page (bake.js) some time before the camera comes, and draws
// one picture in every frame (space.js), with the lines (verses.js) and Velody in it. Everything is a function of the song's time, so winding and
// reloading need nothing.
import { chance, KINDS } from './forms.js';
import { Space } from './space.js';
import { Painter, PICTURE } from './velody.js';
import { Verses } from './verses.js';
import { Way } from './way.js';

const HER = { x: PICTURE / 2, y: PICTURE * 0.54, r: 92 }; // where and how large she is in the picture of her
const AHEAD = 2; // scenes that are built before the camera is in them
const SOON = 7; // s; what begins sooner than that stays as it is when the song or its description is another
const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
const lerp = (a, b, t) => a + (b - a) * t;
const smooth = (t) => (t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t));
const far = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
const rgb = (hex) => [1, 3, 5].map((k) => parseInt(hex.slice(k, k + 2), 16) / 255);
const film = (c) => clamp((c * (2.51 * c + 0.03)) / (c * (2.43 * c + 0.59) + 0.14), 0, 1) ** (1 / 2.2);

export class Take {
  constructor(canvas) {
    this.canvas = canvas;
    this.space = new Space(canvas);
    this.able = !!this.space.gl;
    if (!this.able) return;
    this.equip();
    canvas.addEventListener('webglcontextlost', (e) => {
      e.preventDefault();
      this.able = false;
    });
    canvas.addEventListener('webglcontextrestored', () => {
      const { shapes, cues } = this.verses;
      canvas.width = 0; // so that everything that has its size is made again
      this.space.build();
      this.space.size(this.w, this.h, this.dpr);
      this.equip();
      Object.assign(this.verses, { shapes, cues, beats: this.music?.beats });
      for (const font of shapes.values()) for (const g of font.values()) g.slot = -1;
      this.sets.clear();
      this.spot = null;
      this.able = true;
    });
    this.sets = new Map(); // scene -> its Place on the graphics card
    this.uploads = [];
    this.serial = 0;
    this.scale = 0.8;
    this.rich = this.many = 1;
    this.end();
  }

  equip() {
    const { gl } = this.space;
    this.verses = new Verses(gl);
    this.painter = new Painter(null, gl);
  }

  // ---------------------------------------------------------------- what the server tells

  /** Nothing is known of any song. */
  end() {
    this.music = this.way = null;
    this.plans = [];
    this.verses.clear();
    for (const set of this.sets.values()) set.dispose();
    this.sets.clear();
    this.uploads = [];
    this.worker?.terminate();
    this.worker = null;
    this.beam = 0;
  }

  /** The song, or better measurements of it. */
  play(music) {
    this.music = music;
    this.verses.beats = music.beats;
    this.changed = true;
  }

  /** The scenes from second `from` on; what is near stays as it is. */
  learn(plan, from) {
    this.plans = this.plans.filter((p) => p.from < from - 0.01).concat([{ from, plan }]);
    this.changed = true;
  }

  verse(n, cue, korean) {
    this.verses.tell(n, cue, korean);
  }

  size(w, h, dpr) {
    this.turned = this.w !== w || this.h !== h;
    Object.assign(this, { w, h, dpr });
    this.space.size(w, h, Math.min(dpr, 2));
    if (this.turned) this.changed = true;
  }

  // ---------------------------------------------------------------- laying the way

  lay(now) {
    this.changed = false;
    const { music, plans } = this;
    const scenes = [];
    plans.forEach(({ from, plan }, k) => {
      const until = plans[k + 1]?.from ?? Infinity;
      plan.scenes.forEach((s, i) => {
        if (s.t >= until - 0.05 || (plan.scenes[i + 1]?.t ?? Infinity) <= from + 0.05) return;
        const own = (s.made ??= matter(s));
        const last = scenes.at(-1);
        const thing = own.forms[s.thing];
        scenes.push({ ...s, t: k ? Math.max(s.t, from) : i ? s.t : 0, set: s.set ?? [], link: s.link ?? 'into', hole: thing?.hole ?? HOLE, top: thing?.top ?? TOP, own,
          from: last ? { thing: s.entry, hole: own.forms[s.entry]?.hole ?? HOLE, top: own.forms[s.entry]?.top ?? TOP, room: own.forms[s.entry]?.r ?? 1, high: own.forms[s.entry]?.high ?? 1 } : null, heartRoom: own.heart?.r, thingRoom: thing?.r, thingHigh: thing?.high });
      });
    });
    const lines = (music.lyrics ?? []).filter((l) => l.t != null).map((l) => {
      const s = scenes.findLast((q) => q.t <= l.t + 0.6) ?? scenes[0];
      s.sung = (s.sung ?? -1) + 1;
      const ways = s.words?.length ? s.words : ['stand'];
      return { ...l, on: s.lines?.[l.n]?.on ?? ways[s.sung % ways.length], long: l.text.length };
    });
    const seed = Math.floor(chance([...String(music.id ?? music.title)].reduce((a, c) => (Math.imul(a, 31) + c.codePointAt(0)) | 0, 7)) * 1e6);
    const old = this.turned || now < 0.5 ? null : this.way;
    this.turned = false;
    this.way = new Way({ music: { ...music, duration: music.duration ?? music.beats.duration }, scenes, lines, screen: { w: this.w, h: this.h }, seed }, old, now + SOON);
    for (const s of this.way.scenes) {
      s.weather ??= this.weather(s);
      for (const b of s.boards) b.scene = s;
    }
    const stay = new Set(this.way.scenes);
    for (const [s, set] of this.sets) if (!stay.has(s)) this.forget(s, set);
    this.boards = this.way.scenes.flatMap((s) => s.boards);
  }

  forget(s, set) {
    this.sets.delete(s);
    this.worker?.postMessage({ drop: set.key });
    set.dispose();
    this.uploads = this.uploads.filter((u) => u.set !== set);
  }

  /** Has the scenes built that are near, and lets go of those that lie behind. */
  furnish(t) {
    const { way } = this;
    const k = way.scene(t).k;
    for (const [s, set] of this.sets) if (s.k < k - 1 || s.k > k + AHEAD) this.forget(s, set);
    for (const s of way.scenes.slice(Math.max(0, k - 1), k + AHEAD + 1)) if (!this.sets.has(s)) this.order(s);
  }

  order(s) {
    const { way, space } = this;
    const { own, weather: w } = s;
    const next = way.scenes[s.k + 1];
    const small = s.link === 'lift' && next ? s.round : way.scenes[s.k - 1]?.link === 'onto' ? s.round : 0; // it lies on something, and ends where that ends
    s.small = !!small;
    const set = space.scene();
    set.key = ++this.serial;
    this.sets.set(s, set);
    const plan = { ...own, ground: { relief: 0, wet: 0, ...own.ground } };
    const items = [...s.boards.flatMap((b) => way.host(b).map((it) => ({ ...it, parts: it.parts.map((p) => ({ ...p, matter: own.board })) }))), ...way.things(s, plan)];
    const lamps = [];
    for (const it of items) for (const p of it.parts) {
      const m = own.matters[p.matter];
      if (!(m?.glow > 0.2) || !/ball|post|block|ring|disc|dome|crystal|cone|tube/.test(p.kind)) continue;
      const [c, z, k] = [Math.cos(it.yaw), Math.sin(it.yaw), it.size];
      const large = Math.max(p.w, Math.min(p.h, 3), 0.2) * k;
      lamps.push({ x: it.x + (c * p.x + z * p.z) * k, y: it.y + (p.y + p.h / 2) * k, z: it.z + (c * p.z - z * p.x) * k, r: large * (p.kind === 'ring' ? 1.1 : 1.9) + 0.25, color: [m.r ** 2.2, m.g ** 2.2, m.b ** 2.2], glow: Math.min(0.9, m.glow * (p.kind === 'ring' || large > 3 ? 0.12 : 0.34)) });
    }
    set.shine(lamps);
    const g = own.matters[plan.ground.matter];
    this.worker ??= Object.assign(new Worker(new URL('bake.js', import.meta.url), { type: 'module' }), { onmessage: ({ data }) => this.built(data) });
    this.worker.postMessage({ scene: set.key, items, matters: own.matters, ground: { ...this.relief(s, plan.ground.relief, small), matter: plan.ground.matter },
      light: { top: w.top, low: w.low, sun: w.sun, sunny: w.sunny, fill: w.fill, floor: [g.r ** 2.2, g.g ** 2.2, g.b ** 2.2] } });
  }

  built(data) {
    const set = [...this.sets.values()].find((q) => q.key === data.scene);
    if (!set) return;
    if (data.shaped) this.uploads.push({ set, last: 'shaped' });
    else if (data.done) this.uploads.push({ set, last: 'done' });
    else this.uploads.push({ set, data });
  }

  /** What has been built goes to the graphics card, a little in every frame, and nothing while the camera is on its way through a link. */
  upload(t) {
    const { way } = this;
    const s = way.scene(t);
    const near = (s.k && t - s.t < 0.8) || (way.scenes[s.k + 1] && s.end - t < 1.2);
    const here = this.sets.get(s);
    if (near && here?.shaped && this.sets.get(way.scenes[s.k + 1])?.shaped !== false) return;
    let room = here?.shaped ? 180000 : 4000000; // bytes
    while (this.uploads.length && room > 0) {
      const { set, data, last } = this.uploads.shift();
      if (last) set[last] = true;
      else {
        set.piece(data);
        room -= data.bytes.byteLength;
      }
    }
  }

  /** The heights of the ground of a scene, and how far it goes. */
  relief(s, relief, small) {
    const { way } = this;
    const step = small ? 0.8 : 1.25;
    const reach = 44;
    const [cx, cz] = s.middle;
    const before = way.scenes[s.k - 1]?.link;
    const xs = s.points.map((p) => p[0]);
    const zs = s.points.map((p) => p[1]);
    const [x0, z0] = [Math.floor((Math.min(...xs) - reach) / step) * step, Math.floor((Math.min(...zs) - reach) / step) * step];
    const [nx, nz] = [Math.ceil((Math.max(...xs) + reach - x0) / step) + 1, Math.ceil((Math.max(...zs) + reach - z0) / step) + 1];
    const near = new Uint8Array(nx * nz);
    const heights = new Float32Array(nx * nz);
    const wall = s.leave?.kind === 'tilt' ? s.leave.at : null;
    const f = [Math.cos(s.exit), Math.sin(s.exit)];
    for (let j = 0; j < nz; j++) for (let i = 0; i < nx; i++) {
      const [x, z] = [x0 + i * step, z0 + j * step];
      const k = j * nx + i;
      if (small ? Math.hypot(x - cx, z - cz) > small + step * 0.5 : way.away(s, x, z) > reach) continue;
      if (before === 'tilt' && x < -step) continue;
      if (wall && (x - wall[0]) * f[0] + (z - wall[2]) * f[1] > step) continue;
      near[k] = 1;
      if (relief && !wall && before !== 'tilt') heights[k] = way.ground(s, x, z, relief);
    }
    return { heights, near, x0, z0, step, nx, nz };
  }

  weather(s) {
    const { sky, light, haze, air } = s;
    const a = this.way.sunward(s, light.from ?? 40);
    const e = ((light.height ?? 35) * Math.PI) / 180;
    const strong = light.strong ?? 0.6;
    const w = this.space.weather({ top: sky.top, low: sky.low, sun: light.color, strong, from: [Math.cos(a) * Math.cos(e), Math.sin(e), Math.sin(a) * Math.cos(e)], fill: [0, 0, 0], haze: 0.003 + 0.05 * (haze ?? 0.4) ** 1.6,
      stars: sky.stars ?? 0, clouds: sky.clouds ?? 0, disc: sky.disc ? 1 : 0, air: air ?? 'dust', wet: s.ground?.wet ?? 0, bright: 1.12 });
    const fill = light.fill ?? 0.3;
    w.fill = [0, 1, 2].map((c) => (w.low[c] * 0.5 + w.top[c] * 0.3 + 0.045) * fill * 1.2 + 0.008);
    w.strong = strong;
    w.hazy = w.low.map((v) => film(v * 1.1));
    const day = [0, 1, 2].map((c) => w.sunny[c] * 0.5 + w.low[c] * 0.6 + w.top[c] * 0.3 + w.fill[c]);
    const most = Math.max(...day, 0.02);
    w.lamp = day.map((v) => lerp(1, v / most, 0.3)); // letters keep their brightness and take the colour of the light
    w.ink = rgb(s.ink ?? '#ffffff');
    w.colors = (s.palette ?? []).map(rgb);
    w.wetness = Math.max(w.wet, KINDS[s.own.matters[s.ground?.matter]?.k] === 'water' || KINDS[s.own.matters[s.ground?.matter]?.k] === 'lacquer' ? 1 : 0);
    return w;
  }

  // ---------------------------------------------------------------- every frame

  get ready() {
    return this.able && !!this.music && this.plans.length > 0 && this.w > 0 && this.space.ready();
  }

  /** Before she moves: her place on the stage that she believes to be on. */
  seat(v) {
    if (v.painter !== this.painter) v.into(this.painter, HER.x, HER.y, HER.r);
    v.placeExpr = null;
    v.home = true;
    if (Math.abs(v.target.x - HER.x) + Math.abs(v.target.r - HER.r) > 1) v.place(HER.x, HER.y, HER.r, true);
  }

  /** The scenes that can be seen at a moment, the farthest first, each with the camera in its own measure. */
  layers(t, sig) {
    const { way } = this;
    const s = way.scene(t);
    const cam = way.at(t, s);
    if (!this.still) this.breathe(cam, t, sig);
    const layer = (scene, own) => ({ scene, place: this.sets.get(scene), weather: scene.weather, cam, near: 0.09, far: 240, start: 0, sky: true, ...own });
    const main = layer(s, { lamps: true, motes: true, beam: 0 });
    const out = [main];
    const [prev, next] = [way.scenes[s.k - 1], way.scenes[s.k + 1]];
    const shaped = (q) => q && this.sets.get(q)?.shaped;
    if (shaped(next) && s.leave) { // where it goes
      const { kind, fit } = s.leave;
      const left = s.end - t;
      const c = way.through(cam, s, true);
      if (kind === 'into' || kind === 'under') {
        const pane = opening(s.leave);
        const d = far(cam.eye, pane.at);
        if (left < (kind === 'under' ? 6 : 9) && d < 40) {
          main.near = clamp(d * 0.12, 0.0008, 0.09);
          const start = Math.max(0, d / fit.s - 1);
          out.push(layer(next, { cam: c, start: kind === 'under' ? 0 : start, pane, cut: kind === 'under' ? [0, 1, 0, 0.05] : [1, 0, 0, -0.4] }));
          if (kind === 'into' && left < 1 && covers(way, cam, pane)) { // nothing of this scene is to be seen any more
            out.shift();
            out[0].pane = null;
          }
        }
      } else if (kind === 'onto' && left < 9) {
        main.near = clamp((cam.eye[1] - s.leave.at[1]) * 0.12, 0.0006, 0.09);
        out.push(layer(next, { cam: c, start: Math.max(0, far(c.eye, [0, 1.6, 0]) - 2), sky: false, over: true }));
      } else if (kind === 'lift' && left < 5) {
        Object.assign(main, { sky: false, over: true });
        out.unshift(layer(next, { cam: c, near: 0.004, veil: smooth((left - 0.6) / 3.5) }));
      } else if (kind === 'tilt' && left < 10) out.push(layer(next, { cam: c, sky: false, veil: smooth((left - 7) / 3) }));
    }
    if (shaped(prev)) { // where it came from
      const { kind, fit } = prev.leave;
      const since = t - s.t;
      const c = way.through(cam, s, false);
      if (kind === 'out') {
        const pane = opening({ at: [0, s.from.hole.y, 0], into: [-1, 0, 0], w: s.from.hole.w, h: s.from.hole.h, shape: s.from.hole.shape });
        const d = far(cam.eye, pane.at);
        if (d < 14) {
          main.near = Math.min(main.near, clamp(d * 0.12, 0.0008, 0.09));
          const { into, at } = prev.leave;
          const old = layer(prev, { cam: c, start: Math.max(0, d * fit.s - 1), pane, cut: [...into, into[0] * at[0] + into[1] * at[1] + into[2] * at[2]] });
          if (covers(way, cam, pane)) out.splice(out.indexOf(main), 1, Object.assign(old, { pane: null }));
          else out.splice(out.indexOf(main) + 1, 0, old);
        }
      } else if (kind === 'onto') {
        Object.assign(main, { sky: false, over: true });
        out.unshift(layer(prev, { cam: c, near: 0.0006, far: 90, start: 0 }));
      } else if (kind === 'lift' && far(cam.eye, [s.stand0.x, s.from.top.y, s.stand0.z]) < 14) out.push(layer(prev, { cam: c, start: Math.max(0, far(c.eye, prev.leave.at ?? [prev.middle[0], 1, prev.middle[1]]) - 20), sky: false, over: true, far: 2400, near: 0.4 }));
      else if (kind === 'under' && since < 9) out.push(layer(prev, { cam: c, pane: opening({ kind, at: [0, 0, 0], r: prev.leave.r }), cut: [0, 1, 0, 0.05] }));
      else if (kind === 'tilt' && since < 9) out.push(layer(prev, { cam: c, sky: false, veil: smooth((since - 5) / 4) }));
    }
    // What is above does not leap when the ground becomes another.
    if (s.leave?.kind === 'tilt' || prev?.leave.kind === 'tilt') {
      const [a, b, at] = s.leave?.kind === 'tilt' && (prev?.leave.kind !== 'tilt' || s.end - t < t - s.t) ? [s, next, s.end] : [prev, s, s.t];
      const u = smooth((t - at + 1.6) / 3.2);
      const w = blend(a.weather, b.weather, u);
      for (const l of out) {
        const zenith = l.scene === a ? norm([0, 1, 2].map((c) => lerp(c === 1 ? 1 : 0, a.leave.fit.y[c], u))) : l.scene === b ? norm([0, 1, 2].map((c) => lerp(a.leave.fit.unturn([0, 1, 0])[c], c === 1 ? 1 : 0, u))) : null;
        if (zenith) Object.assign(l, { zenith, weather: { ...l.weather, top: w.top, low: w.low, haze: w.haze, heaven: w.heaven, hazy: w.hazy } });
      }
    }
    return out.filter((l) => l.place?.shaped);
  }

  /** A hand holds the camera: it breathes, and gives a little on every beat. */
  breathe(cam, t, sig) {
    const wave = (a, b) => Math.sin(t * a + b) * 0.6 + Math.sin(t * a * 1.73 + b * 2) * 0.4;
    const r = [cam.look[1] * cam.up[2] - cam.look[2] * cam.up[1], cam.look[2] * cam.up[0] - cam.look[0] * cam.up[2], cam.look[0] * cam.up[1] - cam.look[1] * cam.up[0]];
    const [a, b, c] = [0.004 * wave(0.7, 2), 0.004 * wave(0.8, 5) - 0.006 * sig.pulse * sig.bass, 0.006 * wave(0.43, 4)];
    const look = norm(cam.look.map((v, k) => v + r[k] * a + cam.up[k] * b));
    const d = look[0] * cam.up[0] + look[1] * cam.up[1] + look[2] * cam.up[2];
    cam.up = norm(cam.up.map((v, k) => v - look[k] * d + r[k] * c));
    cam.look = look;
  }

  /** One picture at `t` seconds of the song. `sig`: the live signals of the music; `has`: what the pace allows. False until there is one. */
  frame(t, dt, sig, has, v, step) {
    if (!this.ready) return false;
    t = Math.max(0, t);
    if (this.changed) this.lay(t);
    this.furnish(t);
    this.upload(t);
    const { way, space, verses } = this;
    const s = way.scene(t);
    if (!this.sets.get(s)?.shaped) return false;
    for (const set of this.sets.values()) if (set.done) set.lit = Math.min(1, set.lit + dt / 1.2);
    const layers = this.layers(t, sig);
    const main = layers.find((l) => l.scene === s);
    // What the pace takes away goes slowly, so that nobody sees the step.
    const to = (from, want, rate) => from + clamp(want - from, -rate * dt, rate * dt);
    const alone = layers.length < 2 || !layers.some((l) => l.pane || l.over);
    this.beam = to(this.beam, main && has.mirror && alone && s.weather.wetness > 0.02 ? 1 : 0, 0.9);
    if (main) main.beam = this.beam;
    this.rich = to(this.rich, has.glow ? 1 : 0, 0.8);
    this.many = to(this.many, has.motes, 0.5);
    this.scale = to(this.scale, has.points, 0.12);
    const open = this.still ? 1 : 1 + 0.02 * (sig.energy - 0.6) - 0.012 * sig.pulse * sig.bass;
    const lens = { tx: way.lens.tx * open, ty: way.lens.ty * open };
    space.lens = lens;
    space.time = t;
    for (const l of layers) space.aim(l);
    // her
    const alive = v && v.pos.r > 1;
    const places = new Map();
    const hers = (scene) => {
      if (!alive) return null;
      if (!places.has(scene)) {
        const h = way.read(scene, 'she', t, [0, 0, 0, 0, 0], 5);
        places.set(scene, { x: h[0], y: h[1] + h[4] + h[3] * 1.08, z: h[2], r: h[3], foot: h[1], leap: h[4] });
      }
      return places.get(scene);
    };
    if (alive) this.painter.paint();
    const home = alive ? this.home(layers, s, t, hers) : null;
    if (home) {
      const at = hers(s);
      space.lamps.set([at.x, at.y, at.z, 0.55 + 0.2 * sig.pulse], 0);
      const c = v.color?.[0] ?? [0.8, 0.8, 1];
      space.lampColors.set([c[0] ** 2.2, c[1] ** 2.2, c[2] ** 2.2], 0);
    }
    // the words; those that are sung light up what is around them
    const byScene = new Map(layers.map((l) => [l.scene, l]));
    verses.move(t, step, this.boards, this.music.lyrics ?? [], (q) => byScene.get(q), hers, space);
    const sung = verses.sheets.find((q) => q.board.scene === s && t > q.board.t0 - 0.1 && t < q.board.t1 + 0.3);
    const glow = sung ? smooth((t - sung.board.t0) / 0.5) * smooth((sung.board.t1 + 0.3 - t) / 0.5) : 0;
    space.lamps[7] = 0;
    if (sung) space.lamps.set([sung.board.x + sung.n[0] * 1.2, sung.board.y0 + sung.board.h * 0.5, sung.board.z + sung.n[1] * 1.2, glow * (verses.kind === 'neon' ? 1.6 : /wall|wrap|shadow/.test(sung.board.on) ? 1.1 : 0.45) * (0.8 + 0.5 * sig.pulse)], 4);
    space.lampColors.set((verses.kind === 'neon' && s.weather.colors.length ? brightest(s.weather.colors) : s.weather.ink).map((c) => c ** 2.2), 3);
    space.draw(layers, { time: t, pulse: sig.pulse * (0.4 + 0.6 * sig.bass), rich: this.rich, motes: this.many, scale: this.scale, lens }, (layer, view, flip) => {
      const { gl } = space;
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(false);
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      const card = layer === home ? this.card(layer, v, hers(layer.scene)) : null;
      let done = !card;
      for (const q of verses.sheets) {
        if (!q.shown || q.board.scene !== layer.scene) continue;
        if (!done && q.far < card.far) done = this.put(layer, view, flip, card);
        verses.draw(q, layer, view, flip);
      }
      if (!done) this.put(layer, view, flip, card);
    });
    // The canvas keeps its size, whatever part of it is drawn: a surface of another size would have to be made anew.
    const css = `scale(${(this.canvas.width / space.dw).toFixed(4)}, ${(this.canvas.height / space.dh).toFixed(4)})`;
    if (css !== this.css) this.canvas.style.transform = this.css = css;
    return true;
  }

  /** The layer in which she is: on this side of an opening or beyond it. */
  home(layers, s, t, hers) {
    const main = layers.find((l) => l.scene === s);
    const leave = s.leave;
    const next = leave && layers.find((l) => l.scene.k === s.k + 1);
    const at = hers(s);
    if (next) {
      const { kind } = leave;
      const beyond = kind === 'into' ? (at.x - leave.at[0]) * leave.into[0] + (at.z - leave.at[2]) * leave.into[2] > 0 : kind === 'under' ? at.y < 0 : kind === 'onto' ? s.end - t < 1.2 : false;
      if (beyond) return next;
    }
    const prev = layers.find((l) => l.scene.k === s.k - 1);
    if (prev && s.k) {
      const { kind } = prev.scene.leave;
      if (kind === 'out' && at.x < 0) return prev;
      if (kind === 'lift' && t - s.t < 1) return prev;
    }
    return main ?? layers.at(-1);
  }

  /** Her picture as a card that stands in the place and turns to the camera. */
  card(layer, v, at) {
    const m = at.r / HER.r;
    const { eye, up, look } = layer.cam;
    const right = norm([look[1] * up[2] - look[2] * up[1], look[2] * up[0] - look[0] * up[2], look[0] * up[1] - look[1] * up[0]]);
    const Y = norm([up[0] * 0.6, up[1] * 0.6 + 0.4 * Math.sign(up[1] || 1), up[2] * 0.6]);
    const [x0, y0, x1, y1] = this.painter.around([v]);
    const [mx, my] = [((x0 + x1) / 2 - HER.x) * m, (HER.y - (y0 + y1) / 2) * m];
    const c = [at.x, at.y, at.z];
    return { far: Math.hypot(eye[0] - at.x, eye[2] - at.z), texture: this.painter.picture, at: c.map((q, k) => q + right[k] * mx + Y[k] * my), x: right.map((q) => q * (x1 - x0) * m), y: Y.map((q) => q * (y1 - y0) * m),
      part: [x0 / PICTURE, 1 - y1 / PICTURE, x1 / PICTURE, 1 - y0 / PICTURE], lit: layer.weather.lamp.map((q) => lerp(1, q, 0.6)), mine: at, hop: Math.max(0, HER.y - v.pos.y) * m };
  }

  put(layer, view, flip, card) {
    const { space } = this;
    const { mine: at } = card;
    const w = layer.weather;
    const low = at.foot > -0.05 && at.foot < 0.2 ? 1 / (1 + (at.leap + card.hop) * 1.4) : 0;
    if (!flip && low > 0.05) { // where she stands the ground is a little darker, and what light there is throws her shadow
      space.card(layer, view, { texture: this.blot(), at: [at.x, 0.02, at.z], x: [at.r * 2.6, 0, 0], y: [0, 0, at.r * 2.6], shadow: 0.62 * low });
      const { sun } = w;
      if (sun[1] > 0.2 && w.strong > 0.15) {
        const k = card.y[1] / sun[1];
        const foot = card.at[1] / sun[1];
        space.card(layer, view, { ...card, at: [card.at[0] - sun[0] * foot, 0.02, card.at[2] - sun[2] * foot], y: [-sun[0] * k, 0, -sun[2] * k], shadow: clamp(w.strong * 0.4, 0, 0.45) * low });
      }
    }
    space.card(layer, view, { ...card, flip });
    return true;
  }

  /** A soft dark spot. */
  blot() {
    if (this.spot) return this.spot;
    const { gl } = this.space;
    const n = 64;
    const px = new Uint8Array(n * n * 4);
    for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) px[(y * n + x) * 4 + 3] = 255 * smooth(1 - Math.hypot(x - 31.5, y - 31.5) / 32) ** 1.4;
    this.spot = gl.createTexture();
    gl.activeTexture(gl.TEXTURE10);
    gl.bindTexture(gl.TEXTURE_2D, this.spot);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, n, n, 0, gl.RGBA, gl.UNSIGNED_BYTE, px);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    return this.spot;
  }
}

const HOLE = { x: 0, y: 1.5, z: 0, w: 0.9, h: 0.9, d: 1.2, shape: 'round' };
const TOP = { y: 0.8, r: 0.5 };
const norm = (v) => {
  const l = Math.hypot(...v) || 1;
  return v.map((x) => x / l);
};
const brightest = (colors) => colors.reduce((a, b) => (Math.max(...b) * 2 - Math.min(...b) > Math.max(...a) * 2 - Math.min(...a) ? b : a));
const blend = (a, b, u) => Object.fromEntries(['top', 'low', 'haze', 'heaven', 'hazy'].map((k) => [k, Array.isArray(a[k]) ? a[k].map((v, c) => lerp(v, b[k][c], u)) : lerp(a[k], b[k], u)]));

/** An opening as a surface: its middle and half its sides. */
function opening({ kind, at, into, w, h, r, shape }) {
  if (kind === 'under') return { at: [at[0], 0.012, at[2]], x: [r, 0, 0], y: [0, 0, r], shape: 'pool' };
  return { at, x: [(-into[2] * w) / 2, 0, (into[0] * w) / 2], y: [0, h / 2, 0], shape };
}

/** Whether nothing but the opening is to be seen: every corner of the picture looks through it. */
function covers(way, cam, pane) {
  const n = norm([pane.x[1] * pane.y[2] - pane.x[2] * pane.y[1], pane.x[2] * pane.y[0] - pane.x[0] * pane.y[2], pane.x[0] * pane.y[1] - pane.x[1] * pane.y[0]]);
  const r = [cam.look[1] * cam.up[2] - cam.look[2] * cam.up[1], cam.look[2] * cam.up[0] - cam.look[0] * cam.up[2], cam.look[0] * cam.up[1] - cam.look[1] * cam.up[0]];
  const d = [0, 1, 2].map((c) => pane.at[c] - cam.eye[c]);
  const away = d[0] * n[0] + d[1] * n[1] + d[2] * n[2];
  const inside = pane.shape === 'square' ? 0.98 : pane.shape === 'pool' ? 0.7 : pane.shape === 'keyhole' ? 0.4 : 0.98;
  return [[-1, -1], [1, -1], [-1, 1], [1, 1]].every(([i, j]) => {
    const v = [0, 1, 2].map((c) => cam.look[c] + r[c] * way.lens.tx * 1.04 * i + cam.up[c] * way.lens.ty * 1.04 * j);
    const k = away / (v[0] * n[0] + v[1] * n[1] + v[2] * n[2]);
    if (!(k > 0)) return false;
    const p = [0, 1, 2].map((c) => v[c] * k - d[c]);
    const on = (a) => (p[0] * a[0] + p[1] * a[1] + p[2] * a[2]) / (a[0] ** 2 + a[1] ** 2 + a[2] ** 2);
    const [x, y] = [on(pane.x), on(pane.y)];
    return pane.shape === 'square' ? Math.max(Math.abs(x), Math.abs(y)) < inside : Math.hypot(x, y) < inside;
  });
}

/** The matters and forms of a scene as the page needs them, with the opening or the upper side that a form has. */
function matter(s) {
  const matters = {};
  for (const [name, m] of Object.entries(s.matters)) {
    const [r, g, b] = rgb(m.color);
    matters[name] = { k: KINDS.indexOf(m.kind), r, g, b, glow: m.glow ?? 0, shine: m.shine ?? 0 };
  }
  const forms = {};
  for (const [name, all] of Object.entries(s.forms)) {
    const parts = all.filter((p) => p.kind !== 'hole');
    const hole = all.find((p) => p.kind === 'hole');
    const deep = Math.max(0, ...parts.map((p) => p.z + p.d / 2));
    const top = parts.length ? parts.reduce((a, b) => (b.y + b.h > a.y + a.h ? b : a)) : null;
    forms[name] = { parts, r: Math.max(0.3, ...parts.map((p) => Math.hypot(p.x, p.z) + Math.max(p.w, /rope|sheet|arch|ring|tube/.test(p.kind) ? 0 : p.d) / 2)), high: Math.max(0, ...parts.map((p) => p.y + p.h)),
      hole: hole ? { x: hole.x, y: hole.y + hole.h / 2, z: hole.z, w: hole.w, h: hole.h, d: Math.min(4, 0.4 + deep - hole.z + hole.w * 1.2), shape: hole.shape ?? 'round' } : null, top: top ? { y: top.y + top.h, r: Math.min(top.w, top.d) / 2 } : null };
  }
  const one = s.set?.find((q) => q.how === 'one');
  return { matters, forms, ground: s.ground, board: s.board, heart: one && forms[one.form] ? { r: forms[one.form].r * one.size, high: forms[one.form].high * one.size } : null };
}
