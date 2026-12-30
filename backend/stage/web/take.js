// A song as one take: the page's side of it. It gathers what the server tells of the song (its measurements, the description of its scenes, its
// lines, its pictures), lays the way through them (way.js), has them built beside the page (bake.js) some time before the camera comes, and draws
// one picture in every frame (space.js), with the lines (verses.js) and Velody in it. Everything is a function of the song's time, so winding and
// reloading need nothing.
import { facing } from './encore.js';
import { KINDS } from './forms.js';
import { land } from './obstacles.js';
import { R } from './blocking.js';
import { MIDDLE } from './pace.js';
import { captions, readEnsemble, staged, Troupe } from './ensemble.js';
import { CAST, Space } from './space.js';
import { spoken } from './singalong.js';
import { Singer } from './singer.js';
import { Painter, PICTURE, Velody } from './velody.js';
import { Verses } from './verses.js';
import { lens, linesOf, surface, toward, Way } from './way.js';
import { SongModels } from './song-models.js';

const HER = { x: PICTURE / 2, y: PICTURE * 0.54, r: 92 }; // where and how large she is in the picture of her
const AHEAD = 2; // scenes that are built before the camera is in them
const FAR = 240; // m that can be seen
const SOON = 7; // s; what begins sooner than that stays as it is when the song or its description is another
const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
const lerp = (a, b, t) => a + (b - a) * t;
const smooth = (t) => (t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t));
const far = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
const rgb = (hex) => [1, 3, 5].map((k) => parseInt(hex.slice(k, k + 2), 16) / 255);
const film = (c) => clamp((c * (2.51 * c + 0.03)) / (c * (2.43 * c + 0.59) + 0.14), 0, 1) ** (1 / 2.2);

const MOST_POINTS = 1.6e6; // of the picture: the Fold keeps 60 a second with these, and not with the 3.6 million its open screen would ask for
/** One more drop for a painter that has no page of its own. */
const cast = (painter, id, palette) => {
  const root = {};
  (Painter.all ??= new WeakMap()).set(root, painter);
  return new Velody(root, `ensemble ${id}`, { palette });
};
export class Take {
  constructor(canvas) {
    this.canvas = canvas;
    this.space = new Space(canvas);
    this.able = !!this.space.gl;
    if (!this.able) return;
    this.equip();
    canvas.addEventListener('webglcontextlost', (e) => {
      e.preventDefault();
      for (const scene of this.sets.keys()) this.worker?.postMessage({ drop: scene.id });
      for (const set of this.sets.values()) set.dispose();
      this.sets.clear();
      this.uploads = [];
      this.troupe?.dispose();
      this.troupe = null;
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
      this.able = true;
      if (this.score) this.troupe = new Troupe(this.score, this.painter, cast, HER, 0);
    });
    this.sets = new Map(); // scene -> its Place on the graphics card
    this.uploads = [];
    this.serial = 0;
    this.witness = false; // a rehearsal sets it before the first scene is ordered: every Place then keeps as `stones` what the worker has built, as boxes
    this.scale = 0.8;
    this.rich = this.many = 1;
    this.models = new SongModels((set, placement, packed) => this.modelPiece(set, placement, packed), (set, placement) => this.modelRelease(set, placement));
    this._credits = new Set();
    this._creditFigures = new Map();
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
    this.singer?.play(null);
    this.troupe?.dispose();
    this.troupe = this.score = this.held = this.filmed = null;
    this.music = this.way = this.next = null;
    this.plan = null;
    this.verses.clear();
    for (const set of this.sets.values()) set.dispose();
    this.sets.clear();
    this.uploads = [];
    this.worker?.terminate();
    this.worker = null;
    this.beam = 0;
    this.models?.reset();
    this._credits?.clear();
    this.from = null;
    this.detail = 1;
    this.turned = false;
  }

  /** The song, or better measurements of it. */
  play(music) {
    this.music = music;
    this.lines = linesOf(music);
    this.verses.beats = music.beats;
    this.changed = true;
    this.engage(music);
  }

  /** The group that dances to this recording, when one was sent with it. A song that is measured better brings the same one again. */
  engage({ ensemble, id }) {
    if (this.score?.same(ensemble, id)) return;
    this.troupe?.dispose();
    this.troupe = this.filmed = null;
    this.score = ensemble ? readEnsemble(ensemble, id) : null;
    if (this.score && this.able) this.troupe = new Troupe(this.score, this.painter, cast, HER);
  }

  /** The scenes of the song; what is near stays as it is. */
  learn(plan) {
    this.plan = plan;
    this.changed = true;
  }

  verse(n, cue, korean) {
    this.verses.tell(n, cue, korean);
  }

  size(w, h, dpr) {
    const other = this.w !== w || this.h !== h;
    // One full-bleed scene, with the camera composed for the space between the sleeve and the controls.
    const wide = w > h && w >= 684;
    const top = Math.min(h <= 630 ? 148 : 164, h * 0.32), bottom = Math.min(wide ? 104 : 182, h * 0.36);
    const room = h - top - bottom;
    const { tx, ty } = lens(w, room);
    Object.assign(this, { w, h, dpr, room, lens: { tx, ty: ty * h / room, shift: (bottom - top) / h } });
    this.space.size(w, h, Math.min(dpr, 2, Math.sqrt(MOST_POINTS / (w * h))));
    if (other && this.worker) this.turned = true;
  }

  // ---------------------------------------------------------------- laying the way

  lay(now) {
    this.changed = false;
    this.turned = false;
    this.worker ??= Object.assign(new Worker(new URL('bake.js', import.meta.url), { type: 'module' }), { onmessage: ({ data }) => this.built(data) });
    const { worker, score } = this, { ensemble, ...music } = this.music; // some megabytes that the way has no use for
    const group = worker.score === score ? undefined : score?.route() ?? null; // told once: the scenes that are laid from now on leave them room
    worker.score = score;
    worker.postMessage({ lay: { music, plan: this.plan, screen: { w: this.w, h: this.room } }, keep: now + SOON, anew: now < 0.5 || !this.way, group });
  }

  /** The phone has been opened or folded: the same way with its lines set for the other screen. */
  turn() {
    this.turned = false;
    this.worker.postMessage({ screen: { w: this.w, h: this.room } });
  }

  /** The way has been laid. What of it is as before stays the very same; a wholly new one is taken when its first scene stands, so that nobody looks at nothing. */
  walk(data, anew, turned) {
    const way = Way.of(data);
    way.turned = turned;
    const old = new Map(anew || turned ? [] : (this.next ?? this.way)?.scenes.map((s) => [s.id, s]));
    way.scenes = way.scenes.map((s) => {
      const was = old.get(s.id);
      if (!was) return s;
      s.boards.forEach((b, k) => Object.assign(was.boards[k], b));
      if (was.jumps) land(s, was.jumps);
      return Object.assign(was, s, { boards: was.boards });
    });
    for (const s of way.scenes) {
      s.weather ??= this.weather(way, s);
      for (const b of s.boards) b.scene = s;
    }
    for (const b of way.along?.boards ?? []) b.scene = way.scenes[way.along.k];
    if (this.way && (anew || turned || this.next)) this.next = Object.assign(way, { turned: turned || this.next?.turned });
    else this.take(way);
  }

  take(way) {
    this.from = way.turned && this.way ? { way: this.way, u: 0 } : null; // the camera goes over from the one to the other
    this.way = way;
    this.next = null;
    this.laid = (this.laid ?? 0) + 1;
    for (const s of this.sets.keys()) if (!way.scenes.includes(s)) this.forget(s);
    this.boards = [...way.scenes.flatMap((s) => s.boards), ...(way.along?.boards ?? [])].sort((a, b) => a.shown - b.shown);
    this.held = null;
  }

  forget(s) {
    const set = this.sets.get(s);
    this.sets.delete(s);
    this.worker?.postMessage({ drop: s.id });
    for (const key of set._modelKeys ?? []) this._credits.delete(key);
    set.dispose();
    this.uploads = this.uploads.filter((u) => u.set !== set);
  }

  /** A model has come for a shape of a scene still on the card: it takes the shape's place, and its source joins the credits. */
  modelPiece(set, placement, packed) {
    if (!this.sets.has(set.scene) || set.disposed) return;
    if (!set.addModel(packed)) return;
    set.dropPiece(placement.id);
    (set._modelKeys ??= []).push(packed.key);
    this._credits.add(packed.key);
  }

  /** No model for a shape of a scene still on the card: the shape it was built as comes back. */
  modelRelease(set, placement) {
    if (this.sets.has(set.scene) && !set.disposed) set.unhold(placement.id);
  }

  /** The models now standing in a song, with a figure for the credits to hang on. */
  modelCredits() {
    const out = new Map();
    for (const key of this._credits) {
      let figure = this._creditFigures.get(key);
      if (!figure) { figure = document.createElement('div'); figure.className = 'solid'; this._creditFigures.set(key, figure); }
      out.set(key, figure);
    }
    return out;
  }

  /** Has the scenes built that are near, and lets go of those that lie behind. */
  furnish(t) {
    const { way, next } = this;
    const here = way.scene(t);
    const { k } = here;
    // At a crossing both sides are already built. Retire old meshes and start another scene a little later.
    if (k && t - here.t < 1.2 && !next && this.sets.get(here)?.shaped && this.sets.has(way.scenes[k - 1])) return;
    for (const s of this.sets.keys()) if ((s.k < k - 1 || s.k > k + AHEAD) && !next?.scenes.includes(s)) this.forget(s);
    if (next) {
      const s = next.scene(t);
      if (this.sets.get(s)?.shaped) this.take(next);
      else if (!this.sets.has(s)) this.order(s);
      return;
    }
    for (const s of way.scenes.slice(Math.max(0, k - 1), k + AHEAD + 1)) if (!this.sets.has(s)) this.order(s);
  }

  order(s) {
    const w = s.weather;
    this.sets.set(s, Object.assign(this.space.scene(s.matters), { key: s.id, scene: s, score: this.worker.score }));
    this.worker.postMessage({ scene: s.id, stones: this.witness, light: { top: w.top, low: w.low, sun: w.sun, sunny: w.sunny, fill: w.fill } });
  }

  built(data) {
    if (data.way) return this.walk(data.way, data.anew, data.turned);
    const set = [...this.sets.values()].find((q) => q.key === data.scene);
    if (!set) return;
    if (data.lamps) {
      land(set.scene, data.jumps);
      const { stage } = data;
      set.stage = stage && Object.assign(staged(stage.x, stage.y, stage.z, stage.a), { fits: stage.fits, floor: (x, z) => surface(set.ground, x, z) });
      set.shine(data.lamps);
    } else if (data.shaped) {
      set.ground = data.ground;
      if (data.stones) set.stones = data.stones;
      this.uploads.push({ set, last: 'shaped' });
    } else if (data.done) this.uploads.push({ set, last: 'done' });
    else this.uploads.push({ set, data });
  }

  /** What has been built goes to the graphics card, a little in every frame, and nothing while the camera is on its way through a link. */
  upload(t) {
    const { way } = this;
    const s = way.scene(t);
    const near = (s.k && t - s.t < 1.2) || (way.scenes[s.k + 1] && s.end - t < 1.2);
    const here = this.sets.get(s);
    if (near && here?.shaped && (!way.scenes[s.k + 1] || this.sets.get(way.scenes[s.k + 1])?.shaped)) return;
    if (!near && !this.uploads.length && here?.shaped && this.detail > 0) this.space.uploadTile();
    let room = here?.shaped ? 180000 : 4000000; // bytes
    while (this.uploads.length && room > 0) {
      const { set, data, last } = this.uploads.shift();
      if (last) set[last] = true;
      else {
        set.piece(data);
        if (data.model && !data.lit) this.models?.request(set, data.model);
        room -= data.bytes.byteLength;
      }
    }
  }

  weather(way, s) {
    const { sky, light, haze, air } = s;
    const a = way.sunward(s, light.from ?? 40);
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
    w.day = day.map((v) => v / most);
    w.lamp = w.day.map((v) => lerp(1, v, 0.3)); // letters keep their brightness and take the colour of the light
    w.ink = rgb(s.ink ?? '#ffffff');
    w.colors = (s.palette ?? []).map(rgb);
    w.wetness = Math.max(w.wet, KINDS[s.own.matters[s.ground?.matter]?.k] === 'water' || KINDS[s.own.matters[s.ground?.matter]?.k] === 'lacquer' ? 1 : 0);
    return w;
  }

  // ---------------------------------------------------------------- every frame

  get ready() {
    return this.able && !!this.music && !!this.plan && this.w > 0 && this.space.ready();
  }

  /** Before she moves: her place on the stage that she believes to be on, and what she does when she wants him to sing. */
  seat(v, t, sig) {
    if (v.painter !== this.painter) v.into(this.painter, HER.x, HER.y, HER.r);
    v.placeExpr = null;
    v.home = true;
    if (Math.abs(v.target.x - HER.x) + Math.abs(v.target.y - HER.y) + Math.abs(v.target.r - HER.r) > 1) v.place(HER.x, HER.y, HER.r, true);
    (this.singer ??= new Singer(v)).play(this.way?.along, t, sig);
    const way = this.way;
    if (way) {
      const s = way.scene(t), past = this.past(t, s);
      const yaw = facing(s.encore, t, way.viewpoint(t, s));
      v.body.view = past ? lerp(yaw, facing(past.s.encore, t, past.way.viewpoint(t, past.s)), past.k) : yaw;
      const step = s.crossing;
      v.stunt = step && t >= step.from && t <= step.till ? step : s.jumps?.find((q) => t >= q.from && t <= q.till) ?? s.encore;
      v.stuntTime = t;
    }
  }

  /** Whether the scene has been built in which the song is now. */
  stands(t) {
    return !!this.way && !!this.sets.get(this.way.scene(Math.max(0, t)))?.shaped;
  }

  /** Whether he is wanted to sing now, or was a moment ago and may still be at it. */
  asks(t) {
    const along = this.way?.along;
    return !!along?.place && !this.plan?.away?.length && t > along.from && t < along.till + 5;
  }

  /** The camera and she for a moment after the phone has been opened or folded: still a little as they were on the other screen. */
  past(t, s) {
    const was = this.from?.way.scenes[s.k];
    return was && Math.abs(was.t - s.t) < 0.01 ? { way: this.from.way, s: was, k: 1 - smooth(this.from.u) } : null;
  }

  /** It turns its head from where it looked on the other screen to where it looks on this one, softly and no quicker than elsewhere. */
  settle(t, dt) {
    const old = this.past(t, this.way.scene(t));
    if (!old) return void (this.from = null);
    const { from } = this;
    const to = this.way.at(t).look;
    from.look ??= old.way.at(t, old.s).look;
    from.u = Math.min(1, from.u + dt / 1.6);
    const left = Math.acos(clamp(from.look[0] * to[0] + from.look[1] * to[1] + from.look[2] * to[2], -1, 1));
    from.look = toward(from.look, to, Math.min(0.9 * smooth(from.u * 3), left * 4) * dt);
    if (from.u >= 1 && left < 0.002) this.from = null;
  }

  /** The scenes that can be seen at a moment, the farthest first, each with the camera in its own measure. */
  layers(t, sig) {
    const { way } = this;
    let s = way.scene(t);
    let cam = way.at(t, s);
    const old = this.past(t, s);
    if (old) {
      const c = old.way.at(t, old.s);
      const mix = (key) => cam[key].map((v, k) => lerp(v, c[key][k], old.k));
      const [look, up] = [this.from.look, mix('up')];
      const d = look[0] * up[0] + look[1] * up[1] + look[2] * up[2];
      cam = { eye: mix('eye'), look, up: norm(up.map((v, k) => v - look[k] * d)) };
    }
    if (!this.still) this.breathe(cam, t);
    const shaped = (q) => q && this.sets.get(q)?.shaped;
    // The camera is in another scene when it is through the surface between them, not when the table of that one begins.
    const passes = (q) => q?.leave && /into|out|under/.test(q.leave.kind);
    const last = way.scenes[s.k - 1];
    if (passes(s) && s.end - t < 3 && shaped(way.scenes[s.k + 1]) && way.passed(s, cam)) [cam, s] = [way.through(cam, s, true), way.scenes[s.k + 1]];
    else if (passes(last) && t - s.t < 3 && shaped(last)) {
      const c = way.through(cam, s, false);
      if (!way.passed(last, c)) [cam, s] = [c, last];
    }
    if ((s.leave?.kind === 'under' && s.end - t < 3) || (way.scenes[s.k - 1]?.leave.kind === 'under' && t - s.t < 3)) cam.eye[1] = Math.max(cam.eye[1], 0.002); // no lens can be nearer to a surface
    const layer = (scene, own) => ({ scene, place: this.sets.get(scene), weather: scene.weather, cam, near: 0.09, far: FAR, start: 0, sky: true, ...own });
    const main = layer(s, { lamps: true, motes: true, beam: 0 });
    const out = [main];
    const [prev, next] = [way.scenes[s.k - 1], way.scenes[s.k + 1]];
    /** What lies on something, or on which one stands, is drawn with the same depth as that: each hides the other as it is in the way. */
    const together = (l, [x, y, z], r, fit) => {
      const d = Math.hypot(cam.eye[1] - y, Math.max(0, Math.hypot(cam.eye[0] - x, cam.eye[2] - z) - r));
      main.near = Math.min(main.near, clamp(d * 0.12, 0.0006, 0.09));
      return Object.assign(l, { near: main.near * fit, far: FAR * fit });
    };
    /** And what is around the thing on which one stands, `fit` times as large. */
    const around = (l, fit) => {
      Object.assign(main, { sky: false, far: FAR * fit });
      return Object.assign(l, { near: main.near / fit });
    };
    if (shaped(prev)) { // where it came from
      const { leave } = prev;
      const { kind, fit } = leave;
      const since = t - s.t;
      const c = way.through(cam, s, false);
      if (kind === 'out' && t < Math.max(leave.till, leave.she + 1.2)) {
        const pane = opening({ at: [0, s.from.hole.y, 0], into: [-1, 0, 0], w: s.from.hole.w, h: s.from.hole.h, shape: s.from.hole.shape });
        const d = far(cam.eye, pane.at);
        main.near = Math.min(main.near, clamp(cam.eye[0] * 0.12, 0.0008, 0.09));
        const { into, at } = leave;
        const old = layer(prev, { cam: c, of: main, start: Math.max(0, d * fit.s - leave.reach), pane, cut: [...into, into[0] * at[0] + into[1] * at[1] + into[2] * at[2]] });
        if (covers(this.lens, cam, pane)) out[0] = Object.assign(old, { pane: null });
        else out.push(old);
      } else if (kind === 'onto') { // what was around goes in the air of this scene
        const u = clamp((since - 0.3) / Math.min(9, (s.end - s.t) * 0.45), 0, 1);
        if (u < 1) {
          const above = heaven(prev.weather, s.weather, u);
          out.unshift(layer(prev, { cam: c, heaven: above, ...(u < 0.5 ? thick(above, u * 2) : { bare: true, under: main }) }));
          around(out[0], 1 / fit.s);
        }
      } else if (kind === 'lift' && t < leave.till) {
        const d = far(cam.eye, [s.stand0.x, s.from.top.y, s.stand0.z]);
        out.push(together(layer(prev, { cam: c, start: Math.max(0, d * fit.s - leave.reach), sky: false }), [s.stand0.x, s.from.top.y, s.stand0.z], s.from.room, fit.s));
      } else if (kind === 'under') { // the pool closes again
        const long = Math.min(9, s.end - s.t - 1);
        const r = leave.r * (1 - smooth((since - long * 0.45) / (long * 0.55)));
        main.near = Math.min(main.near, clamp(cam.eye[1] * 0.12, 0.0002, 0.09));
        if (r > 0.01) out.push(layer(prev, { cam: c, of: main, pane: opening({ kind, at: [0, 0, 0], r }, cam.eye[1]), cut: [0, 1, 0, 0.05] }));
      } else if (kind === 'tilt' && since < 9) out.push(layer(prev, { cam: c, sky: false, veil: smooth((since - 5) / 4) }));
    }
    if (shaped(next) && s.leave) { // where it goes
      const { leave } = s;
      const { kind, fit } = leave;
      const left = s.end - t;
      const c = way.through(cam, s, true);
      if (kind === 'into' && t >= leave.from) {
        const u = Math.max(0.001, comes(leave, s, t)); // where it is in the picture from the first moment on it opens like an eye
        const pane = opening({ ...leave, w: leave.w * u, h: leave.h * u });
        const d = far(cam.eye, pane.at);
        const before = (pane.at[0] - cam.eye[0]) * leave.into[0] + (pane.at[2] - cam.eye[2]) * leave.into[2];
        main.near = Math.min(main.near, clamp(before * 0.12, 0.0008, 0.09));
        const beyond = layer(next, { cam: c, of: main, start: Math.max(0, d / fit.s - 1), pane, cut: [1, 0, 0, -0.4] });
        if (left < 1 && covers(this.lens, cam, pane)) return [Object.assign(beyond, { pane: null })]; // nothing of this scene is to be seen any more
        out.push(beyond);
      } else if (kind === 'under' && left < 6) { // it opens before one's feet
        const pane = opening({ ...leave, r: leave.r * smooth((6 - left) / 2.5) }, cam.eye[1]);
        main.near = Math.min(main.near, clamp(cam.eye[1] * 0.12, 0.0002, 0.09));
        out.push(layer(next, { cam: c, of: main, pane, cut: [0, 1, 0, 0.05] }));
      } else if (kind === 'onto' && t >= leave.from) out.push(together(layer(next, { cam: c, start: Math.max(0, far(c.eye, [0, 1.6, 0]) - 2), sky: false, ...uncovered(next, comes(leave, s, t)) }), leave.at, s.thingRoom, 1 / fit.s));
      else if (kind === 'lift') { // what is around all of this comes out of the air
        const u = clamp(1 - (left - 0.6) / Math.min(7, (s.end - s.t) * 0.45), 0, 1);
        if (u > 0) {
          const above = heaven(s.weather, next.weather, u);
          out.unshift(layer(next, { cam: c, heaven: above, ...(u > 0.5 ? thick(above, 2 - u * 2) : { bare: true, under: main }) }));
          around(out[0], fit.s);
        }
      } else if (kind === 'tilt' && left < 10) out.push(layer(next, { cam: c, sky: false, veil: smooth((left - 7) / 3) }));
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

  /** A little drift of the lens, independent of the beat. */
  breathe(cam, t) {
    const wave = (a, b) => Math.sin(t * a + b) * 0.6 + Math.sin(t * a * 1.73 + b * 2) * 0.4;
    const r = [cam.look[1] * cam.up[2] - cam.look[2] * cam.up[1], cam.look[2] * cam.up[0] - cam.look[0] * cam.up[2], cam.look[0] * cam.up[1] - cam.look[1] * cam.up[0]];
    const [a, b, c] = [0.0016 * wave(0.43, 2), 0.0014 * wave(0.47, 5), 0.001 * wave(0.28, 4)];
    const look = norm(cam.look.map((v, k) => v + r[k] * a + cam.up[k] * b));
    const d = look[0] * cam.up[0] + look[1] * cam.up[1] + look[2] * cam.up[2];
    cam.up = norm(cam.up.map((v, k) => v - look[k] * d + r[k] * c));
    cam.look = look;
  }

  /** What the pace takes away goes slowly, so that nobody sees the step. */
  temper(dt, has, step, mirror) {
    const to = (from, want, rate) => from + clamp(want - from, -rate * dt, rate * dt);
    this.beam = to(this.beam, mirror ? 1 : 0, 0.9);
    this.rich = to(this.rich, has.glow ? 1 : 0, 0.8);
    this.optics = to(this.optics ?? 0, step < 2 ? 1 : 0, 1.6);
    this.detail = to(this.detail, step <= MIDDLE ? 1 : 0, 0.8); // keep colour at the starting step, but not relief
    this.many = to(this.many, has.motes, 0.5);
    this.scale = to(this.scale, has.points, 0.12);
  }

  /** One picture at `t` seconds of the song. `sig`: the live signals of the music; `has`: what the pace allows. False until there is one. */
  frame(t, dt, sig, has, v, step) {
    if (!this.ready) return false;
    t = Math.max(0, t);
    if (this.changed) this.lay(t);
    if (!this.way) return false;
    if (this.turned) this.turn();
    this.furnish(t);
    if (this.from) this.settle(t, dt);
    this.upload(t);
    const { way, space, verses } = this;
    const s = way.scene(t);
    if (!this.stands(t) || v?.painter !== this.painter) return false; // she comes in before there is a picture
    for (const set of this.sets.values()) if (set.done) set.lit = Math.min(1, set.lit + dt / 1.2);
    if (this.together(t, dt, sig, has, v, step)) return true;
    const layers = this.layers(t, sig);
    const main = layers.find((l) => l.scene === s);
    // What only the scene has in which the camera is, a mirror, motes and the light of her and of the words, is gone when it goes over into another.
    const own = (s.k ? smooth((t - s.t) / 1.2) : 1) * (s.leave ? smooth((s.end - t) / 1.2) : 1);
    const alone = layers.length < 2 || !layers.some((l) => l.pane || l.over);
    this.temper(dt, has, step, main && has.mirror && alone && s.weather.wetness > 0.02);
    if (main) main.beam = this.beam * own;
    const { tx, ty, shift } = this.lens; // that of this screen, even while the way is still that of another; it stays as it is: only the camera moves
    const view = { tx, ty, shift };
    space.lens = view;
    space.time = t;
    for (const l of layers) space.aim(l);
    // her
    const away = this.plan.away ?? []; // what he does not want to see while this song plays
    const alive = v.pos.r > 1 && !away.includes('velody');
    const places = new Map();
    const hers = (scene) => {
      if (!alive) return null;
      if (!places.has(scene)) {
        const h = way.read(scene, 'she', t, [0, 0, 0, 0, 0], 5);
        const old = this.past(t, scene);
        if (old) old.way.read(old.s, 'she', t, [0, 0, 0, 0, 0], 5).forEach((v, k) => (h[k] = lerp(h[k], v, old.k)));
        const up = way.upright(scene, t);
        const foot = up[1] > 0.99 ? Math.max(h[1], surface(this.sets.get(scene)?.ground, h[0], h[2])) : h[1];
        if (scene.encore && main?.scene === scene) main.mark = [h[0], foot, h[2], h[3]];
        places.set(scene, { x: h[0] + up[0] * h[4], y: foot + up[1] * h[4], z: h[2] + up[2] * h[4], r: h[3], up });
      }
      return places.get(scene);
    };
    const homes = alive ? this.homes(layers, s, t) : null;
    if (homes?.length === 2) {
      const [first, second] = homes[0].scene.k < homes[1].scene.k ? homes : [homes[1], homes[0]];
      const { fit, she, kind } = first.scene.leave;
      if (kind !== 'under') {
        // The two floors may have pushed her to different places. Cross the threshold on one path in both measures.
        const a = hers(first.scene), b = hers(second.scene);
        const p = fit.back([a.x, a.y, a.z]);
        const u = smooth((t - she + 1.1) / 2.2);
        b.x = lerp(p[0], b.x, u);
        b.y = lerp(p[1], b.y, u);
        b.z = lerp(p[2], b.z, u);
        b.r = lerp(a.r / fit.s, b.r, u);
        [a.x, a.y, a.z] = fit.point([b.x, b.y, b.z]);
        a.r = b.r * fit.s;
      }
    }
    if (alive) {
      const points = (this.canvas.height * this.scale) / (2 * view.ty); // of the screen for a metre that is a metre away
      this.painter.seen(Math.max(0, ...homes.map((l) => {
        const at = hers(l.scene);
        const off = (at.x - l.cam.eye[0]) * l.cam.look[0] + (at.y - l.cam.eye[1]) * l.cam.look[1] + (at.z - l.cam.eye[2]) * l.cam.look[2];
        return off > 0 ? (1.2 * at.r * points) / off / HER.r : 0;
      })));
      this.painter.paint();
    }
    // At the moment in which she goes over from one scene into another neither the air nor the light of the one or the other is on her.
    const goes = Math.max(...[way.scenes[s.k - 1], s].map((q) => (q?.leave ? smooth(1.15 - Math.abs(t - q.leave.she)) : 0)));
    if (alive) for (const layer of homes) layer.card = this.card(layer, v, hers(layer.scene), goes);
    if (alive) {
      const at = hers(s);
      const head = main?.card?.shade;
      space.lamps.set([head?.[0] ?? at.x, head?.[1] ?? at.y, head?.[2] ?? at.z, (0.55 + 0.2 * sig.pulse) * own * (1 - goes)], 0);
      const c = v.color?.[0] ?? [0.8, 0.8, 1];
      space.lampColors.set([c[0] ** 2.2, c[1] ** 2.2, c[2] ** 2.2], 0);
    } else space.lamps[3] = 0;
    // the words; those that are sung light up what is around them
    const byScene = new Map(layers.map((l) => [l.scene, l]));
    verses.move(t, step, this.boards, [...this.lines, ...spoken(way.along)], (q) => byScene.get(q), hers, space);
    const sheets = away.includes('letters') ? [] : this.troupe ? verses.sheets.filter((q) => !q.board.held) : verses.sheets; // what went with the lens of the group is not laid anew yet
    const sung = sheets.find((q) => q.board.scene === s && t > q.board.t0 && t < q.board.t1);
    const glow = sung ? smooth((t - sung.board.t0) / 0.35) * smooth((sung.board.t1 - t) / 0.35) : 0;
    if (main?.card && layers.length === 1) {
      const duration = Math.min(s.end, way.duration) - s.t;
      const accent = s.t + duration * (s.hook ? .42 : .62);
      const hold = smooth(1 - Math.abs(t - accent) / Math.min(4, Math.max(1, duration * .24)));
      const prev = way.scenes[s.k - 1]?.leave, next = s.leave;
      const clear = prev && (/lift|out/.test(prev.kind) ? prev.till : /onto|under|tilt/.test(prev.kind) ? s.t + 9.3 : s.t);
      const until = next && (/into|onto/.test(next.kind) ? next.from : s.end - ({ under: 6, lift: 7.6, tilt: 10 }[next.kind] ?? 0));
      const room = smooth((t - (clear ?? s.t)) / 1.2) * smooth(((until ?? s.end) - t) / 1.2);
      main.focus = hold * room * this.optics * (s.move === 'push' || s.hook ? 1 : 0.65);
    }
    space.lamps[7] = 0;
    if (sung) space.lamps.set([sung.board.x + sung.n[0] * 1.2, sung.board.y0 + sung.board.h * 0.5, sung.board.z + sung.n[1] * 1.2, glow * (verses.kind === 'neon' ? 1.6 : /wall|wrap|shadow/.test(sung.board.on) ? 1.1 : 0.45) * (0.8 + 0.5 * sig.pulse) * own], 4);
    if (sung) space.words.set([(sung.board.w * sung.board.fit) / 2, (sung.board.h * sung.board.fit) / 2]); // half its size: what is behind it steps back
    space.lampColors.set((verses.kind === 'neon' && s.weather.colors.length ? brightest(s.weather.colors) : s.weather.ink).map((c) => c ** 2.2), 3);
    space.draw(layers, { time: t, pulse: sig.pulse * (0.4 + 0.6 * sig.bass), rich: this.rich, detail: this.detail, motes: this.many * own, scale: this.scale, lens: view }, (layer, view, flip) => {
      this.among();
      const { card } = layer;
      let done = !card;
      for (const q of sheets) {
        if (!q.shown || q.board.scene !== layer.scene) continue;
        // At a crossing or a change of screen the line being read still has priority over her.
        if (!done && (q.far < card.far || (!flip && t >= q.board.t0 - 0.45 && t <= q.board.read))) {
          space.card(layer, view, card, flip);
          done = true;
        }
        verses.draw(q, layer, view, flip);
      }
      if (!done) space.card(layer, view, card, flip);
    });
    return this.present();
  }

  /** Before anything is drawn that is not of the place but in it. */
  among() {
    const { gl } = this.space;
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    gl.depthMask(false);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
  }

  /** The canvas keeps its size, whatever part of it is drawn: a surface of another size would have to be made anew. */
  present() {
    const { canvas, space } = this;
    const css = `scale(${(canvas.width / space.dw).toFixed(4)}, ${(canvas.height / space.dh).toFixed(4)})`;
    if (css !== this.css) canvas.style.transform = this.css = css;
    return true;
  }

  // ---------------------------------------------------------------- a group

  /** Why she has this moment of the song for herself; null when the group has it. */
  solo(t) {
    const { troupe, way } = this;
    if (!troupe) return 'no ensemble';
    const due = troupe.entrance.due(t); // it wants to be asked in every frame
    const { along } = way;
    if (along?.place && t > Math.min(along.from, along.hold[0]) - 1.6 && t < Math.max(along.till, along.hold[1]) + 2.8) return 'she calls him to sing';
    if (this.plan.away?.includes('velody')) return 'nobody is wanted';
    return due ?? (troupe.ready() ? null : 'the painter is not ready');
  }

  /** The same moment as the group dances it: in the scene of the song, but before their own camera, which cuts. There are no links to go through, and no scene shines
   *  into the other. False when she is alone; then nothing has been drawn. */
  together(t, dt, sig, has, v, step) {
    const { way, space, verses, troupe } = this;
    let why = this.solo(t);
    const built = (q) => !!this.sets.get(q)?.shaped;
    const s = why ? null : troupe.scene(way, t, built);
    const place = s && this.sets.get(s), stage = place?.score === this.score ? place?.stage : null;
    if (s && !stage?.fits) why = stage ? 'no room in this scene' : 'the scene was laid without them';
    this.why = why;
    if (why) {
      this.filmed = null;
      if (troupe?.rest()) v.wardrobe.build(v.time); // the drops share one buffer for what they wear
      return false;
    }
    const { weather } = s;
    const { lens } = this, { tx, ty, shift } = lens;
    const free = { tx, ty: (ty * this.room) / this.h };
    const away = this.plan.away ?? [];
    this.temper(dt, has, step, has.mirror && weather.wetness > 0.02);
    const layer = (this.filmed = { scene: s, place, weather, cam: troupe.camera(t, stage, free), near: 0.09, far: FAR, start: 0, sky: true, lamps: true, motes: true, beam: this.beam, held: null });
    space.lens = { tx, ty, shift };
    space.time = t;
    space.aim(layer);
    troupe.move({ t, dt, clock: v.time, sig, step, stage, layer, lens, points: (this.canvas.height * this.scale) / (2 * ty) });
    troupe.paint();
    const cards = [];
    for (const p of troupe.here) if (p.painted) cards.push(troupe.lay(p, this.card(layer, p.v, { x: p.x, y: p.y, z: p.z, r: R, up: UPRIGHT }, 0, { texture: troupe.picture, part: (box) => troupe.part(p, box) }), weather));
    cards.sort((a, b) => b.far - a.far);
    const { at, color } = troupe.light();
    space.lamps.set([...at, 0.55 + 0.2 * sig.pulse], 0);
    space.lampColors.set(color, 0);
    // The words go with the lens, one line at a time, and nobody stands before them.
    this.held ??= captions(this.boards);
    verses.move(t, step, this.held, this.lines, () => layer, () => null, space);
    const sheets = away.includes('letters') ? [] : verses.sheets.filter((q) => q.board.held && q.ink && t >= q.board.shown && t < q.board.till);
    let glow = 0;
    for (const q of sheets) {
      q.shown = true;
      const held = troupe.hold(q, layer, tx, free.ty);
      const { t0, t1 } = q.board;
      glow = smooth((t - t0) / 0.35) * smooth((t1 - t) / 0.35);
      layer.held = { ...held, sung: glow > 0.03 };
    }
    space.lamps.set([stage.x, stage.y + 5 * R, stage.z, glow * (verses.kind === 'neon' ? 1.6 : 0.45) * (0.8 + 0.5 * sig.pulse)], 4); // their light falls on the stage
    space.lampColors.set((verses.kind === 'neon' && weather.colors.length ? brightest(weather.colors) : weather.ink).map((c) => c ** 2.2), 3);
    space.draw([layer], { time: t, pulse: sig.pulse * (0.4 + 0.6 * sig.bass), rich: this.rich, detail: this.detail, motes: this.many, scale: this.scale, lens: space.lens }, (_, view, flip) => {
      this.among();
      if (!flip) for (const card of cards) space.shadow(layer, view, card);
      for (const card of cards) space.card(layer, view, card, flip);
      if (!flip) for (const q of sheets) verses.draw(q, layer, view, false);
    });
    return this.present();
  }

  /** For rehearsals: what was drawn last, {why, scene, ...Troupe.state()}. `why`: the reason for which she is alone, or null. */
  rehearsal() {
    const { filmed, troupe, why = 'nothing has been drawn' } = this;
    return { why, ...(filmed && troupe && { scene: filmed.scene.k, ...troupe.state(filmed, this.w, this.h) }) };
  }

  /** The layers in which she is drawn: on this side of a link or beyond it, and while she goes through an opening on both, for she is partly here and partly there. */
  homes(layers, s, t) {
    const { scenes } = this.way;
    const [prev, next] = [scenes[s.k - 1], scenes[s.k + 1]];
    const k = prev && t < prev.leave.she ? s.k - 1 : next && t >= s.leave.she ? s.k + 1 : s.k;
    const link = [prev, s].find((q) => q?.leave && /into|out|under/.test(q.leave.kind) && Math.abs(t - q.leave.she) < 1.1);
    const of = layers.filter((l) => l.scene.k === k || (link && (l.scene === link || l.scene.k === link.k + 1)));
    return of.length ? of : [layers.find((l) => l.scene === s) ?? layers.at(-1)];
  }

  /** Her picture as a card that stands in the place and turns to the camera. `field`: of one of a group, where in which picture it is: {texture, part(box)}. */
  card(layer, v, at, goes, field = null) {
    const m = at.r / HER.r;
    const { eye, up } = layer.cam;
    const { right, weather } = layer;
    const roll = dot(right, at.up);
    const X = norm(right.map((v, k) => v - at.up[k] * roll));
    const Y = norm(up.map((v, k) => v * 0.6 + at.up[k] * 0.4));
    // The picture includes a large transparent glow. Stand its moving silhouette, not its rectangle, on the ground.
    const rise = (v.sole + v.airborne - HER.y) * m;
    if (layer.place.ground && at.up[1] > 0.99) {
      for (const joint of CAST) {
        const p = v.body.at[joint];
        if (!p.r) continue;
        const dx = (p.x - HER.x) * m, dy = (v.sole - p.y) * m;
        at.y = Math.max(at.y, surface(layer.place.ground, at.x + X[0] * dx + Y[0] * dy, at.z + X[2] * dx + Y[2] * dy) - Y[1] * (dy - p.r * m));
      }
    }
    at.x += Y[0] * rise;
    at.y += Y[1] * rise;
    at.z += Y[2] * rise;
    const box = this.painter.around([v]);
    const [x0, y0, x1, y1] = box;
    const [mx, my] = [((x0 + x1) / 2 - HER.x) * m, (HER.y - (y0 + y1) / 2) * m];
    const c = [at.x, at.y, at.z];
    const shade = field ? null : (layer.place.caster ??= new Float32Array(CAST.length * 4)); // the ground reckons with one body; what lies under a group is Space.shadow()
    const joints = v.body.at;
    if (shade) for (let i = 0; i < CAST.length; i++) {
      const p = joints[CAST[i]];
      const dx = (p.x - HER.x) * m, dy = (HER.y - p.y) * m;
      for (let j = 0; j < 3; j++) shade[4 * i + j] = c[j] + X[j] * dx + Y[j] * dy;
      shade[4 * i + 3] = p.r * m;
    }
    return { far: Math.hypot(eye[0] - at.x, eye[2] - at.z), texture: field ? field.texture : this.painter.picture, at: c.map((q, k) => q + X[k] * mx + Y[k] * my), x: X.map((q) => q * (x1 - x0) * m), y: Y.map((q) => q * (y1 - y0) * m),
      part: field ? field.part(box) : [x0 / PICTURE, 1 - y1 / PICTURE, x1 / PICTURE, 1 - y0 / PICTURE].map((q) => q * this.painter.dpr), lit: weather.day.map((q) => lerp(0.98, q, 0.6 * (1 - goes))), clear: goes, side: [dot(X, weather.sun), dot(Y, weather.sun)], mine: at, axes: [X, Y], shade };
  }
}

const UPRIGHT = [0, 1, 0];
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];

const norm = (v) => {
  const l = Math.hypot(...v) || 1;
  return v.map((x) => x / l);
};
/** A scene that goes into the air, `u` from 0 to 1: what is far goes first, and in the end it is like the sky behind it. */
const thick = (weather, u) => ({ weather: { ...weather, haze: weather.haze * (1.2 / weather.haze) ** (u * u) }, veil: smooth(u * 2 - 1) });
/** What is above while that happens: the lights of the one sky go out, and then those of the other come. */
const heaven = (a, b, u) => {
  const [w, k] = u < 0.5 ? [a, 1 - u * 2] : [b, u * 2 - 1];
  return { ...w, ...blend(a, b, u), heaven: w.heaven.map((v, c) => (c < 3 ? v * k : v)), sunny: w.sunny.map((v) => v * k) };
};
const brightest = (colors) => colors.reduce((a, b) => (Math.max(...b) * 2 - Math.min(...b) > Math.max(...a) * 2 - Math.min(...a) ? b : a));
const blend = (a, b, u) => Object.fromEntries(['top', 'low', 'haze', 'heaven', 'hazy'].map((k) => [k, Array.isArray(a[k]) ? a[k].map((v, c) => lerp(v, b[k][c], u)) : lerp(a[k], b[k], u)]));

/** How far the next scene has come out, 0..1, since it lies in this one. */
const comes = (leave, s, t) => smooth((t - Math.max(leave.from, s.t)) / 1.4);
/** A scene that lies on a thing is uncovered from one side to the other: nothing of it is there at once. */
const uncovered = ({ middle, round }, u) => (u < 1 ? { cut: [-1, 0, 0, round * (1 - 2 * u) - middle[0]] } : {});

/** An opening as a surface: its middle and half its sides. A pool lies on the ground, always between it and the eye at height `y`. */
function opening({ kind, at, into, w, h, r, shape }, y) {
  if (kind === 'under') return { at: [at[0], Math.min(0.012, Math.max(1e-6, y) * 0.5), at[2]], x: [r, 0, 0], y: [0, 0, r], shape: 'pool' };
  return { at, x: [(-into[2] * w) / 2, 0, (into[0] * w) / 2], y: [0, h / 2, 0], shape };
}

/** Whether nothing but the opening is to be seen: every corner of the picture looks through it. */
function covers({ tx, ty, shift }, cam, pane) {
  const n = norm([pane.x[1] * pane.y[2] - pane.x[2] * pane.y[1], pane.x[2] * pane.y[0] - pane.x[0] * pane.y[2], pane.x[0] * pane.y[1] - pane.x[1] * pane.y[0]]);
  const r = [cam.look[1] * cam.up[2] - cam.look[2] * cam.up[1], cam.look[2] * cam.up[0] - cam.look[0] * cam.up[2], cam.look[0] * cam.up[1] - cam.look[1] * cam.up[0]];
  const d = [0, 1, 2].map((c) => pane.at[c] - cam.eye[c]);
  const away = d[0] * n[0] + d[1] * n[1] + d[2] * n[2];
  const inside = pane.shape === 'square' ? 0.98 : pane.shape === 'pool' ? 0.7 : pane.shape === 'keyhole' ? 0.4 : 0.98;
  return [[-1, -1], [1, -1], [-1, 1], [1, 1]].every(([i, j]) => {
    const v = [0, 1, 2].map((c) => cam.look[c] + r[c] * tx * 1.04 * i + cam.up[c] * ty * (1.04 * j - shift));
    const k = away / (v[0] * n[0] + v[1] * n[1] + v[2] * n[2]);
    if (!(k > 0)) return false;
    const p = [0, 1, 2].map((c) => v[c] * k - d[c]);
    const on = (a) => (p[0] * a[0] + p[1] * a[1] + p[2] * a[2]) / (a[0] ** 2 + a[1] ** 2 + a[2] ** 2);
    const [x, y] = [on(pane.x), on(pane.y)];
    return pane.shape === 'square' ? Math.max(Math.abs(x), Math.abs(y)) < inside : Math.hypot(x, y) < inside;
  });
}
