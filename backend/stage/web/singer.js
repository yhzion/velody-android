// How she plays the moment in which she wants him to sing (singalong.js): what she does with her body, her face, her hands and the microphone. All of it is a
// function of the song's time, so winding and reloading need nothing.
import { pose, SIZE } from './body.js';
import { lipsAt } from './face.js';
import { spoken } from './singalong.js';
import { drawn } from './wardrobe.js';

const lerp = (a, b, t) => a + (b - a) * t;
const smooth = (t) => (t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t));

const TO = { front: 0.34, call: 0.26, out: 0.32, ear: 0.3, joy: 0.24, back: 0.4 }; // s in which she is in the pose; it begins on the beat
const DEG = Math.PI / 180;
const straight = { head: [0, -6 * DEG, 0], twist: 0, turn: 0 };
// Every pose twice: as she holds it, and as she is on the beat. The hands are seen from the shoulder, in arm lengths: outwards, down, towards him.
const at = (more) => pose({ ...straight, ...more });
const MOUTH = { handR: [-0.3, 0.42, 0.45], elbowR: 0.6 }; // the microphone is at her mouth
const POSES = {
  front: [at({ ...MOUTH, handL: [-0.62, 0.1, 0.35], elbowL: 0.6 }), at({ ...MOUTH, handL: [-0.75, -0.1, 0.35], elbowL: 0.6, hips: [0, 9, 0] })],
  call: [at({ ...MOUTH, handL: [-0.72, -0.5, 0.3], elbowL: 0.8, side: 5 * DEG }), at({ ...MOUTH, handL: [-0.6, -0.72, 0.3], elbowL: 0.8, side: 9 * DEG, hips: [3, 8, 0] })],
  out: [at({ handR: [0.3, 0.4, 0.87], elbowR: 0.3, handL: [-0.7, 0.05, 0.45], elbowL: 0.4, lean: 16 * DEG }), at({ handR: [0.3, 0.32, 0.9], elbowR: 0.3, handL: [-0.62, -0.42, 0.35], elbowL: 0.5, lean: 22 * DEG, hips: [0, 8, 0] })], // the other hand waves him in
  ear: [at({ handR: [0.32, 0.4, 0.86], elbowR: 0.3, handL: [-0.26, -0.2, 0.15], elbowL: 0.8, side: -13 * DEG, head: [16 * DEG, -4 * DEG, -15 * DEG], hips: [-7, 2, 0] }),
    at({ handR: [0.32, 0.34, 0.88], elbowR: 0.3, handL: [-0.24, -0.22, 0.15], elbowL: 0.8, side: -17 * DEG, head: [18 * DEG, -4 * DEG, -19 * DEG], hips: [-10, 7, 0] })],
  joy: [at({ handR: [0.42, -0.36, 0.4], elbowR: 0.9, handL: [-0.5, -0.5, 0.3], elbowL: 0.9 }), at({ handR: [0.36, -0.5, 0.4], elbowR: 0.9, handL: [-0.42, -0.62, 0.3], elbowL: 0.9, hips: [0, 12, 0] })],
};
POSES.back = POSES.front;
const HANDS = { front: 'open', call: 'open', out: 'open', ear: 'flat', joy: 'open', back: 'open' };
// The axis of the microphone from her hand on, and how much nearer to him than she the hand is: to the right, down, towards him.
const AXIS = { front: [-0.5, -0.8, 0.3], call: [-0.5, -0.82, 0.2], out: [-0.1, -0.3, 0.95], ear: [-0.06, -0.34, 0.94], joy: [0.4, -0.85, 0.35], back: [-0.5, -0.8, 0.3] };
const NEAR = { front: 0, call: 0, out: 1, ear: 0.8, joy: 0.1, back: 0 };
const FEELS = { front: { joy: 0.6, mischief: 0.3 }, call: { joy: 0.9, passion: 0.2 }, out: { joy: 0.7, awe: 0.4 }, ear: { mischief: 0.6, confusion: 0.35 }, joy: { mirth: 0.9, love: 0.35 }, back: { joy: 0.6 } };
const LIMBS = { armL: 1, armR: 1, legs: 0, bold: 1 };
const NONE = { armL: 0, armR: 0, legs: 0 };

/** How she holds herself at second t: {step, k: how much of her it is, pose, axis, near}. A function of the time alone. */
export function played({ steps }, t, beat = 0, out = new Float32Array(SIZE)) {
  let i = -1;
  while (i < steps.length - 1 && steps[i + 1].t <= t) i++;
  if (i < 0) return null;
  const { t: since, do: now } = steps[i];
  const u = smooth((t - since) / TO[now]);
  if (now === 'back' && u >= 1) return null;
  const k = now === 'front' && !i ? u : now === 'back' ? 1 - u : 1;
  const was = steps[i - 1]?.do ?? now;
  const down = 0.5 + 0.5 * Math.cos(2 * Math.PI * beat); // 1 on the beat
  const [a0, a1, b0, b1] = [...POSES[was], ...POSES[now]];
  for (let c = 0; c < SIZE; c++) out[c] = lerp(lerp(a0[c], a1[c], down), lerp(b0[c], b1[c], down), u);
  const axis = AXIS[was].map((v, c) => lerp(v, AXIS[now][c], u));
  return { i, step: now, since, k, pose: out, axis, near: lerp(NEAR[was], NEAR[now], u), hand: HANDS[u > 0.5 ? now : was] };
}

const MIC = { box: [-16, -14, 16, 50], ball: [-16, -16, 16, 16], colors: ['#23202e', '#cfd7ea', '#ff4f7d'] };
const STICK = 'a M-6.5 2H6.5L4.4 44Q0 48 -4.4 44Z|c M-8 -4H8V4H-8Z|w o 0 15 1.7|ha1.6 M-3 8L-2 38';
const BALL = 'b o 0 0 14 14|lb1.1 M-13 -4Q0 -9 13 -4|lb1.1 M-13 4Q0 9 13 4|lb1.1 M-4 -13Q-9 0 -4 13|lb1.1 M4 -13Q9 0 4 13|lb2.2 M-14 0H14|hw2.6 M-8 -7Q-5 -10 -1 -10.5';

/** Plays the moment on her: once a frame, before she moves. */
export class Singer {
  constructor(v) {
    this.v = v;
    this.pose = new Float32Array(SIZE);
    this.on = false;
    this.step = -1;
  }

  /** `along`: the moment as it has been laid, or null. */
  play(along, t, sig) {
    const { v } = this;
    const p = along?.place && t < along.till + 1 ? played(along, t, sig.phase, this.pose) : null;
    if (!p) {
      if (this.on) this.leave();
      return;
    }
    if (!this.on) this.come();
    this.now = p;
    this.k = p.k;
    const { act } = this;
    Object.assign(act, { limbs: p.step === 'back' ? NONE : LIMBS, trunk: 0.85 * p.k, head: p.k, armL: p.k, armR: p.k, shapeL: p.hand, shapeR: 'grip', stickR: Math.atan2(p.axis[1], p.axis[0]), scaleL: 1.3, scaleR: 1.3 + 0.6 * p.near });
    v.act = act;
    v.gaze = { yaw: p.step === 'ear' ? -0.42 : 0, pitch: -0.1, until: v.time + 0.3 }; // into the lens, wherever her head is turned
    v.interest = null;
    const call = along.calls.findLast((c) => c.t <= t && t < c.end + 0.1);
    if (call) lipsAt((this.line = this.line?.n === call.n ? this.line : spoken({ calls: [call] })[0]), t, sig.lips); // she calls it: her mouth leaves the song for that long
    else if (p.step === 'ear') sig.lips.k = 0;
    if (p.i === this.step) return;
    this.step = p.i;
    v.feel(FEELS[p.step], { at: v.time + 0.18, hold: 4 });
    if (p.step === 'joy' && t - p.since < 0.3) {
      v.jump(2.6);
      v.enjoy(1.2);
      v.splash(4, 4.6);
    }
  }

  come() {
    const { v } = this;
    this.on = true;
    this.act = { pose: this.pose, legs: 0 };
    this.aside = v.wardrobe.worn.filter((w) => w.gone == null && w.piece.slot === 'prop'); // she has one right hand
    v.wardrobe.away(this.aside);
    v.held = this;
  }

  leave() {
    const { v } = this;
    this.on = false;
    this.step = -1;
    v.act = v.held = null;
    for (const w of this.aside) if (w.until == null) v.wardrobe.put({ op: '+', name: w.name, way: w.way, colors: w.colors, pattern: w.pattern, text: w.text }, null); // and takes up again what she had
  }

  /** The microphone in her right hand, for whoever draws what she wears. It is a thing in space: pointed at him one sees its head, and the rest behind it. */
  draw(wardrobe) {
    const { v, now } = this;
    const tip = v.body.at.handR;
    if (!now || !tip.r) return;
    const { colors } = MIC;
    const [stick, ball] = [['stick', STICK, MIC.box], ['ball', BALL, MIC.ball]].map(([name, art, box]) => wardrobe.tailor.drawing(`held ${name} ${colors}`, () => ({ svg: drawn(art, box, colors), box })));
    const [x, y, z] = now.axis;
    const l = Math.hypot(x, y, z);
    const s = tip.s * smooth(tip.r / (4 * tip.s)) * 1.15;
    const flat = Math.hypot(x, y) / l; // how long it seems
    const [dx, dy] = [x / Math.hypot(x, y), y / Math.hypot(x, y)];
    const size = 0.9 + 0.65 * now.near;
    const palm = v.body.at.tipR;
    const grip = palm.r / 10.7; // it lies in the palm, under the fingers
    const [hx, hy] = [palm.x + Math.cos(palm.a) * 3.5 * grip, palm.y + Math.sin(palm.a) * 3.5 * grip];
    const reach = 26 * s * size * Math.max(0.42, flat); // from the hand to the head of it
    const [bx, by] = [hx + dx * reach, hy + dy * reach];
    const depth = palm.z * palm.s;
    const k = s * size;
    // its own axis goes down from the head: turned so that it runs from the head to the hand and beyond
    wardrobe.sheet(stick, MIC.box, bx, by, -dy * k * lerp(1, 1.1, now.near), dx * k, -dx * k * Math.max(0.5, flat), -dy * k * Math.max(0.5, flat), 1, depth + 6.2 * grip);
    wardrobe.sheet(ball, MIC.ball, bx, by, k * 1.02, 0, 0, k * 1.02, 1, depth + 60 * s);
  }
}
