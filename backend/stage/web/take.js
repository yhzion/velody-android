// A song as one take: the page's side of it. It gathers what the server tells of the song (its measurements, the description of its scenes, its
// lines, its pictures), lays the way through them (way.js), has them built beside the page (bake.js) some time before the camera comes, and draws
// one picture in every frame (space.js), with the lines (verses.js) and Velody in it. Everything is a function of the song's time, so winding and
// reloading need nothing.
import { KINDS } from './forms.js';
import { Space } from './space.js';
import { spoken } from './singalong.js';
import { Singer } from './singer.js';
import { across, Painter, PICTURE } from './velody.js';
import { Verses } from './verses.js';
import { lens, linesOf, toward, Way } from './way.js';

const HER = { x: PICTURE / 2, y: PICTURE * 0.54, r: 92 }; // where and how large she is in the picture of her
const AHEAD = 2; // scenes that are built before the camera is in them
const FAR = 240; // m that can be seen
const SOON = 7; // s; what begins sooner than that stays as it is when the song or its description is another
const TOP = 0.92; // in halves of the picture above its middle: no higher are words moved for her sake
const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
const lerp = (a, b, t) => a + (b - a) * t;
const smooth = (t) => (t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t));
const far = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
const rgb = (hex) => [1, 3, 5].map((k) => parseInt(hex.slice(k, k + 2), 16) / 255);
const film = (c) => clamp((c * (2.51 * c + 0.03)) / (c * (2.43 * c + 0.59) + 0.14), 0, 1) ** (1 / 2.2);

const MOST_POINTS = 1.6e6; // of the picture: the Fold keeps 60 a second with these, and not with the 3.6 million its open screen would ask for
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
    this.singer?.play(null);
    this.music = this.way = this.next = this.score = null;
    this.points = [];
    this.wide = across(1); // how far she reaches there to each side, with those who dance beside her
    this.plan = null;
    this.lift = this.space.lift = 0;
    this.verses.clear();
    for (const set of this.sets.values()) set.dispose();
    this.sets.clear();
    this.uploads = [];
    this.worker?.terminate();
    this.worker = null;
    this.beam = 0;
    this.from = null;
    this.turned = false;
  }

  /** The song, or better measurements of it. */
  play(music) {
    this.music = music;
    this.lines = linesOf(music);
    this.verses.beats = music.beats;
    this.changed = true;
  }

  /** The scenes of the song; what is near stays as it is. */
  learn(plan) {
    this.plan = plan;
    this.changed = true;
  }

  /** The choreography, when it is another: wherever she dances the point of the song she needs room for arms and legs. */
  dances(v) {
    const score = v?.dancer?.score;
    if (!score || score === this.score || v.dancer.id !== this.music.id) return;
    this.score = score;
    const { beats } = this.music.beats;
    const at = (count) => beats[clamp(Math.round(score.first + count * score.per), 0, beats.length - 1)];
    // While she dances all of it she stands before the space and not in it: nothing there has to make room for her.
    const points = score.whole.length ? [] : score.slots.filter((s) => s.is === 'point' && s.point !== false).map((s) => [at(s.from), at(s.from + s.counts)]);
    const wide = across(score.dancers);
    if (`${points}` === `${this.points}` && wide === this.wide) return;
    this.points = points;
    this.wide = wide;
    this.changed = true;
  }

  verse(n, cue, korean) {
    this.verses.tell(n, cue, korean);
  }

  size(w, h, dpr) {
    const other = this.w !== w || this.h !== h;
    Object.assign(this, { w, h, dpr, lens: lens(w, h) });
    this.space.size(w, h, Math.min(dpr, 2, Math.sqrt(MOST_POINTS / (w * h))));
    if (other && this.worker) this.turned = true;
  }

  // ---------------------------------------------------------------- laying the way

  lay(now) {
    this.changed = false;
    this.turned = false;
    this.worker ??= Object.assign(new Worker(new URL('bake.js', import.meta.url), { type: 'module' }), { onmessage: ({ data }) => this.built(data) });
    this.worker.postMessage({ lay: { music: { ...this.music, points: this.points, wide: this.wide }, plan: this.plan, screen: { w: this.w, h: this.h } }, keep: now + SOON, anew: now < 0.5 || !this.way });
  }

  /** The phone has been opened or folded: the same way with its lines set for the other screen. */
  turn() {
    this.turned = false;
    this.worker.postMessage({ screen: { w: this.w, h: this.h } });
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
  }

  forget(s) {
    const set = this.sets.get(s);
    this.sets.delete(s);
    this.worker?.postMessage({ drop: s.id });
    set.dispose();
    this.uploads = this.uploads.filter((u) => u.set !== set);
  }

  /** Has the scenes built that are near, and lets go of those that lie behind. */
  furnish(t) {
    const { way, next } = this;
    const { k } = way.scene(t);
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
    this.sets.set(s, Object.assign(this.space.scene(), { key: s.id }));
    this.worker.postMessage({ scene: s.id, light: { top: w.top, low: w.low, sun: w.sun, sunny: w.sunny, fill: w.fill } });
  }

  built(data) {
    if (data.way) return this.walk(data.way, data.anew, data.turned);
    const set = [...this.sets.values()].find((q) => q.key === data.scene);
    if (!set) return;
    if (data.lamps) set.shine(data.lamps);
    else if (data.shaped) this.uploads.push({ set, last: 'shaped' });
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

  /** She stands before the space and not in it: it is drawn without her. `floor`: how high she reaches then, in halves of the picture above its middle. */
  out = false;
  floor = 0;
  lift = 0; // halves of the picture by which it is moved up

  /** How far up it has to be moved for the words that are being sung to stand above her, as far as there is room above them. Until others are sung it stays. */
  raise(layer, t) {
    if (!this.out) return 0;
    let low = Infinity, high = -Infinity;
    for (const { board: b, shown, ink, model } of this.verses.sheets) {
      if (!shown || !ink || b.scene !== layer?.scene || t < b.t0 - 0.4 || t > b.t1) continue;
      for (let k = 0; k < 4; k++) { // the four corners of where its words are
        const at = height(layer.view, model, k & 1 ? ink.x1 : ink.x0, k & 2 ? ink.y1 : ink.y0);
        if (at === null) continue;
        low = Math.min(low, at - this.lift);
        high = Math.max(high, at - this.lift);
      }
    }
    return low < Infinity ? clamp(this.floor - low, 0, Math.max(0, TOP - high)) : this.lift;
  }

  /** Before she moves: her place on the stage that she believes to be on, and what she does when she wants him to sing. */
  seat(v, t, sig) {
    if (v.painter !== this.painter) v.into(this.painter, HER.x, HER.y, HER.r);
    v.placeExpr = null;
    v.home = true;
    if (Math.abs(v.target.x - HER.x) + Math.abs(v.target.r - HER.r) > 1) v.place(HER.x, HER.y, HER.r, true);
    (this.singer ??= new Singer(v)).play(this.way?.along, t, sig);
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

  zoom(t, s) {
    const old = this.past(t, s);
    return old ? lerp(this.way.zoom(t), old.way.zoom(t), old.k) : this.way.zoom(t);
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
    if (!this.still) this.breathe(cam, t, sig);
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
        if (covers(this.lens, cam, pane, this.lift)) out[0] = Object.assign(old, { pane: null });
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
        if (left < 1 && covers(this.lens, cam, pane, this.lift)) return [Object.assign(beyond, { pane: null })]; // nothing of this scene is to be seen any more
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
    this.dances(v);
    if (this.changed) this.lay(t);
    if (!this.way) return false;
    if (this.turned) this.turn();
    this.furnish(t);
    if (this.from) this.settle(t, dt);
    this.upload(t);
    const { way, space, verses } = this;
    const s = way.scene(t);
    if (!this.stands(t) || (!this.out && v?.painter !== this.painter)) return false; // she comes in before there is a picture
    for (const set of this.sets.values()) if (set.done) set.lit = Math.min(1, set.lit + dt / 1.2);
    const layers = this.layers(t, sig);
    const main = layers.find((l) => l.scene === s);
    // What the pace takes away goes slowly, so that nobody sees the step.
    const to = (from, want, rate) => from + clamp(want - from, -rate * dt, rate * dt);
    // What only the scene has in which the camera is, a mirror, motes and the light of her and of the words, is gone when it goes over into another.
    const own = (s.k ? smooth((t - s.t) / 1.2) : 1) * (s.leave ? smooth((s.end - t) / 1.2) : 1);
    const alone = layers.length < 2 || !layers.some((l) => l.pane || l.over);
    this.beam = to(this.beam, main && has.mirror && alone && s.weather.wetness > 0.02 ? 1 : 0, 0.9);
    if (main) main.beam = this.beam * own;
    this.rich = to(this.rich, has.glow ? 1 : 0, 0.8);
    this.many = to(this.many, has.motes, 0.5);
    this.scale = to(this.scale, has.points, 0.12);
    const open = (this.still ? 1 : 1 + 0.02 * (sig.energy - 0.6) - 0.012 * sig.pulse * sig.bass) / this.zoom(t, s);
    const { tx, ty } = this.lens; // that of this screen, even while the way is still that of another
    const view = { tx: tx * open, ty: ty * open };
    space.lens = view;
    space.time = t;
    for (const l of layers) space.aim(l);
    // her
    const away = this.plan.away ?? []; // what he does not want to see while this song plays
    const alive = !this.out && v && v.pos.r > 1 && !away.includes('velody');
    const places = new Map();
    const hers = (scene) => {
      if (!alive) return null;
      if (!places.has(scene)) {
        const h = way.read(scene, 'she', t, [0, 0, 0, 0, 0], 5);
        const old = this.past(t, scene);
        if (old) old.way.read(old.s, 'she', t, [0, 0, 0, 0, 0], 5).forEach((v, k) => (h[k] = lerp(h[k], v, old.k)));
        const up = way.upright(scene, t);
        const k = h[4] + h[3] * 1.08;
        places.set(scene, { x: h[0] + up[0] * k, y: h[1] + up[1] * k, z: h[2] + up[2] * k, r: h[3], foot: h[1], leap: h[4], up });
      }
      return places.get(scene);
    };
    if (alive) this.painter.paint();
    // At the moment in which she goes over from one scene into another neither the air nor the light of the one or the other is on her.
    const goes = Math.max(...[way.scenes[s.k - 1], s].map((q) => (q?.leave ? smooth(1.15 - Math.abs(t - q.leave.she)) : 0)));
    const homes = alive ? this.homes(layers, s, t) : [];
    if (alive) {
      const at = hers(s);
      space.lamps.set([at.x, at.y, at.z, (0.55 + 0.2 * sig.pulse) * own * (1 - goes)], 0);
      const c = v.color?.[0] ?? [0.8, 0.8, 1];
      space.lampColors.set([c[0] ** 2.2, c[1] ** 2.2, c[2] ** 2.2], 0);
    } else space.lamps[3] = 0;
    // the words; those that are sung light up what is around them
    const byScene = new Map(layers.map((l) => [l.scene, l]));
    verses.move(t, step, this.boards, [...this.lines, ...spoken(way.along)], (q) => byScene.get(q), hers, space);
    // What is sung while she stands before the space is not behind her.
    space.lift = this.lift += (this.raise(main, t) - this.lift) * (1 - Math.exp(-3 * dt));
    const sheets = away.includes('letters') ? [] : verses.sheets;
    const sung = sheets.find((q) => q.board.scene === s && t > q.board.t0 && t < q.board.t1);
    const glow = sung ? smooth((t - sung.board.t0) / 0.35) * smooth((sung.board.t1 - t) / 0.35) : 0;
    space.lamps[7] = 0;
    if (sung) space.lamps.set([sung.board.x + sung.n[0] * 1.2, sung.board.y0 + sung.board.h * 0.5, sung.board.z + sung.n[1] * 1.2, glow * (verses.kind === 'neon' ? 1.6 : /wall|wrap|shadow/.test(sung.board.on) ? 1.1 : 0.45) * (0.8 + 0.5 * sig.pulse) * own], 4);
    if (sung) space.words.set([(sung.board.w * sung.board.fit) / 2, (sung.board.h * sung.board.fit) / 2]); // half its size: what is behind it steps back
    space.lampColors.set((verses.kind === 'neon' && s.weather.colors.length ? brightest(s.weather.colors) : s.weather.ink).map((c) => c ** 2.2), 3);
    space.draw(layers, { time: t, pulse: sig.pulse * (0.4 + 0.6 * sig.bass), rich: this.rich, motes: this.many * own, scale: this.scale, lens: view }, (layer, view, flip) => {
      const { gl } = space;
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(false);
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      const card = homes.includes(layer) ? this.card(layer, v, hers(layer.scene), goes) : null;
      let done = !card;
      for (const q of sheets) {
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

  /** The layers in which she is drawn: on this side of a link or beyond it, and while she goes through an opening on both, for she is partly here and partly there. */
  homes(layers, s, t) {
    const { scenes } = this.way;
    const [prev, next] = [scenes[s.k - 1], scenes[s.k + 1]];
    const k = prev && t < prev.leave.she ? s.k - 1 : next && t >= s.leave.she ? s.k + 1 : s.k;
    const link = [prev, s].find((q) => q?.leave && /into|out|under/.test(q.leave.kind) && Math.abs(t - q.leave.she) < 1.1);
    const of = layers.filter((l) => l.scene.k === k || (link && (l.scene === link || l.scene.k === link.k + 1)));
    return of.length ? of : [layers.find((l) => l.scene === s) ?? layers.at(-1)];
  }

  /** Her picture as a card that stands in the place and turns to the camera. */
  card(layer, v, at, goes) {
    const m = at.r / HER.r;
    const { eye, up, look } = layer.cam;
    const right = norm([look[1] * up[2] - look[2] * up[1], look[2] * up[0] - look[0] * up[2], look[0] * up[1] - look[1] * up[0]]);
    const Y = norm(up.map((v, k) => v * 0.6 + at.up[k] * 0.4));
    const [x0, y0, x1, y1] = this.painter.around([v]);
    const [mx, my] = [((x0 + x1) / 2 - HER.x) * m, (HER.y - (y0 + y1) / 2) * m];
    const c = [at.x, at.y, at.z];
    return { far: Math.hypot(eye[0] - at.x, eye[2] - at.z), texture: this.painter.picture, at: c.map((q, k) => q + right[k] * mx + Y[k] * my), x: right.map((q) => q * (x1 - x0) * m), y: Y.map((q) => q * (y1 - y0) * m),
      part: [x0 / PICTURE, 1 - y1 / PICTURE, x1 / PICTURE, 1 - y0 / PICTURE], lit: layer.weather.day.map((q) => lerp(0.98, q, 0.6 * (1 - goes))), clear: goes, side: [0, 1].map((k) => { const d = [right, Y][k]; const { sun } = layer.weather; return d[0] * sun[0] + d[1] * sun[1] + d[2] * sun[2]; }), mine: at, hop: Math.max(0, HER.y - v.pos.y) * m };
  }

  put(layer, view, flip, card) {
    const { space } = this;
    const { mine: at } = card;
    const w = layer.weather;
    const low = (Math.max(0, at.up[1]) * (1 - card.clear) * smooth(1.6 - at.foot) * smooth(1 + at.foot * 4)) / (1 + (Math.max(0, at.foot) + at.leap + card.hop) * 1.4);
    if (!flip && low > 0.01) { // where she stands the ground is a little darker, and what light there is throws her shadow
      space.card(layer, view, { texture: this.blot(), at: [at.x, 0.02, at.z], x: [at.r * 2.6, 0, 0], y: [0, 0, at.r * 2.6], shadow: 0.8 * low });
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

/** How high the point (x, y) of a sheet of words is seen, in halves of the picture above its middle; null when it is behind the lens. */
function height(view, m, x, y) {
  const px = m[0] * x + m[4] * y + m[12], py = m[1] * x + m[5] * y + m[13], pz = m[2] * x + m[6] * y + m[14];
  const far = view[3] * px + view[7] * py + view[11] * pz + view[15];
  return far > 0.01 ? (view[1] * px + view[5] * py + view[9] * pz + view[13]) / far : null;
}

/** Whether nothing but the opening is to be seen: every corner of the picture looks through it. */
function covers({ tx, ty }, cam, pane, lift) {
  const n = norm([pane.x[1] * pane.y[2] - pane.x[2] * pane.y[1], pane.x[2] * pane.y[0] - pane.x[0] * pane.y[2], pane.x[0] * pane.y[1] - pane.x[1] * pane.y[0]]);
  const r = [cam.look[1] * cam.up[2] - cam.look[2] * cam.up[1], cam.look[2] * cam.up[0] - cam.look[0] * cam.up[2], cam.look[0] * cam.up[1] - cam.look[1] * cam.up[0]];
  const d = [0, 1, 2].map((c) => pane.at[c] - cam.eye[c]);
  const away = d[0] * n[0] + d[1] * n[1] + d[2] * n[2];
  const inside = pane.shape === 'square' ? 0.98 : pane.shape === 'pool' ? 0.7 : pane.shape === 'keyhole' ? 0.4 : 0.98;
  return [[-1, -1], [1, -1], [-1, 1], [1, 1]].every(([i, j]) => {
    const v = [0, 1, 2].map((c) => cam.look[c] + r[c] * tx * 1.04 * i + cam.up[c] * ty * (1.04 * j - lift));
    const k = away / (v[0] * n[0] + v[1] * n[1] + v[2] * n[2]);
    if (!(k > 0)) return false;
    const p = [0, 1, 2].map((c) => v[c] * k - d[c]);
    const on = (a) => (p[0] * a[0] + p[1] * a[1] + p[2] * a[2]) / (a[0] ** 2 + a[1] ** 2 + a[2] ** 2);
    const [x, y] = [on(pane.x), on(pane.y)];
    return pane.shape === 'square' ? Math.max(Math.abs(x), Math.abs(y)) < inside : Math.hypot(x, y) < inside;
  });
}
