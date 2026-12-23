// What she plays while a song is sung: a list of acts, each at the moment of a word. A plan for the whole song comes from the server
// (song_acting.py); wherever there is none yet, a rule reads the words, the loudness and the beat, so that she always acts.
import { tempo } from './face.js';

const hash = (s) => [...s].reduce((h, c) => Math.imul(h ^ c.codePointAt(0), 16777619), 2166136261) >>> 0;
const plain = (s) => s.toLowerCase().replace(/\([^)]*\)/g, '').replace(/[^\p{L}\p{N}]+/gu, ' ').trim();

// What a word lets her feel, the first that fits: [the word, feelings, ...others for the next time it comes].
const WORDS = [
  [/울지|tears?\b|cry|crying|눈물|울어|울고|울었|泣|涙/i, { sad: 0.9, longing: 0.4 }, { grief: 0.8, tender: 0.3 }, { longing: 0.9, sad: 0.5 }],
  [/웃|smil|laugh|하하|haha|笑/i, { joy: 1, mirth: 0.3 }, { mirth: 0.95 }, { bliss: 0.9, tender: 0.3 }, { mischief: 0.6, joy: 0.7 }],
  [/사랑|\blov(e|er|ing|in)\b|♥|愛|恋|好き|좋아/i, { love: 1 }, { tender: 0.7, bliss: 0.6 }, { love: 0.8, shy: 0.7 }, { passion: 0.6, love: 0.8 }],
  [/싫|미워|hate|짜증|지겨|닥쳐|shut up|嫌/i, { disgust: 0.9, anger: 0.3 }, { anger: 0.9 }, { defiance: 0.8, disgust: 0.5 }],
  [/아파|아픈|hurt|pain|broke|break|부서|무너|짓누르|痛/i, { pain: 0.9 }, { sad: 0.8, pain: 0.5 }, { grief: 0.7, defiance: 0.3 }],
  [/그리|보고 ?싶|miss you|기다|wait|돌아|come back|会いたい/i, { longing: 1 }, { longing: 0.8, tender: 0.5 }, { sad: 0.6, dream: 0.5 }],
  [/무서|두려|scared|afraid|fear|귀신|ghost|怖/i, { fear: 0.9 }, { fear: 0.6, resolve: 0.7 }],
  [/깜짝|놀라|surpris|갑자기|suddenly|\bwow\b|\boh my\b|\bomg\b|驚/i, { surprise: 1 }, { surprise: 0.8, joy: 0.6 }, { awe: 0.9 }],
  [/꿈|dream|구름|cloud|둥둥|float|夢/i, { dream: 1 }, { dream: 0.7, awe: 0.4 }, { dream: 0.7, longing: 0.6 }],
  [/별|\bstars?\b|하늘|\bsky\b|달빛|moon|반짝|shin(e|ing)|눈부|blind|빛|星|空/i, { awe: 0.9 }, { awe: 0.6, dream: 0.6 }, { joy: 0.6, awe: 0.6 }],
  [/부끄|수줍|shy|두근|설레|butterfl|blush|ドキ/i, { shy: 1 }, { shy: 0.7, joy: 0.6 }, { love: 0.6, shy: 0.8 }],
  [/혼자|외로|alone|lonely|empty|텅|한숨|ひとり/i, { sad: 0.8, weary: 0.4 }, { longing: 0.7, sad: 0.6 }, { weary: 0.8 }],
  [/지쳐|지친|피곤|tired|졸려|sleep|잠들|자장/i, { weary: 1 }, { weary: 0.7, bliss: 0.5 }],
  [/왜|\bwhy\b|몰라|모르|don'?t know|누구|\bwho\b|뭐|what\b|どうして|なに/i, { confusion: 0.9 }, { confusion: 0.7, sad: 0.5 }, { cool: 0.6, confusion: 0.5 }],
  [/거짓|\bli(e|ar|es)\b|속여|뻔|fake|pretend|척/i, { disgust: 0.7, sad: 0.5 }, { cool: 0.8, disgust: 0.5 }, { sad: 0.7, anger: 0.7 }],
  [/절대|never|포기|\bno\b|안 ?돼|아니|stop|그만/i, { defiance: 0.9 }, { resolve: 0.9 }, { anger: 0.6, resolve: 0.6 }],
  [/미친|crazy|미쳐|\bmad\b|wild|몰아|터져|\bboom\b|bang|狂/i, { mirth: 0.7, defiance: 0.6 }, { passion: 0.9, anger: 0.3 }, { surprise: 0.6, mirth: 0.7 }],
  [/이겨|이기|\bwin\b|최고|\bbest\b|queen|king|boss|여왕|세상에서|world/i, { pride: 1 }, { pride: 0.7, cool: 0.6 }, { resolve: 0.8, pride: 0.5 }],
  [/비밀|secret|쉿|몰래|속삭|whisper|秘密/i, { mischief: 0.7, cool: 0.4 }, { shy: 0.5, mischief: 0.6 }],
  [/춤|danc|move|흔들|shake|踊/i, { joy: 0.9, cool: 0.3 }, { mirth: 0.6, passion: 0.5 }, { cool: 0.8, joy: 0.4 }],
  [/심장|가슴|\bheart|맘|마음|心/i, { love: 0.7, longing: 0.5 }, { tender: 0.9 }, { passion: 0.8, tender: 0.3 }],
  [/달콤|sweet|candy|사탕|honey|baby|cute|귀여|예쁘|pretty|甘|かわい/i, { mischief: 0.7, love: 0.4 }, { bliss: 0.7, shy: 0.5 }, { joy: 0.7, shy: 0.4 }],
  [/안녕|good ?bye|\bbye\b|떠나|leave|멀어|さよなら/i, { longing: 0.6, tender: 0.6 }, { sad: 0.7, tender: 0.5 }],
];
// And when no word says it: by how loud it is, in a song that is sad, bright or tough.
const POOLS = {
  dark: [[{ longing: 0.8 }, { sad: 0.7 }, { tender: 0.6, sad: 0.4 }, { dream: 0.7 }, { weary: 0.6, longing: 0.4 }, { resolve: 0.4, sad: 0.5 }],
    [{ longing: 0.9, passion: 0.4 }, { sad: 0.8, resolve: 0.4 }, { defiance: 0.6, sad: 0.5 }, { tender: 0.8 }, { pain: 0.6, longing: 0.5 }, { dream: 0.6, longing: 0.6 }],
    [{ passion: 1 }, { grief: 0.8 }, { passion: 0.7, sad: 0.6 }, { anger: 0.6, sad: 0.7 }, { passion: 0.7, resolve: 0.6 }, { longing: 1, passion: 0.5 }]],
  bright: [[{ tender: 0.8 }, { shy: 0.7 }, { dream: 0.7 }, { mischief: 0.6 }, { bliss: 0.7 }, { cool: 0.6 }],
    [{ joy: 0.8 }, { mischief: 0.8 }, { shy: 0.6, joy: 0.5 }, { cool: 0.7 }, { bliss: 0.8 }, { awe: 0.7 }, { pride: 0.7 }],
    [{ joy: 1 }, { passion: 0.9 }, { mirth: 0.9 }, { love: 0.9 }, { awe: 0.9 }, { mischief: 0.6, joy: 0.8 }, { surprise: 0.5, joy: 0.8 }]],
  tough: [[{ cool: 0.9 }, { defiance: 0.6 }, { mischief: 0.6 }, { resolve: 0.6 }, { confusion: 0.5, cool: 0.5 }],
    [{ cool: 1 }, { defiance: 0.9 }, { mischief: 0.8 }, { pride: 0.8 }, { disgust: 0.5, cool: 0.6 }, { resolve: 0.9 }],
    [{ defiance: 1 }, { anger: 0.8, joy: 0.3 }, { passion: 0.9 }, { mirth: 0.7, defiance: 0.5 }, { pride: 1 }, { anger: 0.6, resolve: 0.7 }]],
};
const BETWEEN = { // nobody sings: she dances
  dark: [{ dream: 0.9 }, { longing: 0.8 }, { tender: 0.8 }, { resolve: 0.6, sad: 0.4 }, { weary: 0.5, dream: 0.5 }, { bliss: 0.6, sad: 0.3 }],
  bright: [{ joy: 0.9 }, { cool: 0.9 }, { bliss: 0.9 }, { mischief: 0.8 }, { passion: 0.5, joy: 0.7 }, { mirth: 0.8 }, { pride: 0.8 }],
  tough: [{ cool: 1 }, { defiance: 0.8 }, { mirth: 0.8 }, { pride: 0.9 }, { mischief: 0.8 }, { resolve: 0.8 }],
};

const main = (mix) => Object.keys(mix).reduce((a, b) => (mix[b] > mix[a] ? b : a));
const LONG = 3.4; // seconds of a line that hold more than one act
const APART = 1.1; // between two acts

/** When each word of a line is sung: [{ text, t }]. */
export function wordsOf(line) {
  let k = 0;
  const size = [...line.text.replace(/\s/g, '')].length || 1;
  const end = line.end ?? line.t + 4;
  return line.text.split(/\s+/).filter(Boolean).map((text) => {
    const t = line.chars?.[k] ?? line.t + ((end - line.t) * 0.85 * k) / size;
    k += [...text].length;
    return { text, t };
  });
}

/** Whether a song is dark, bright or tough, as far as its words tell. */
function temper(lyrics) {
  const all = lyrics.map((l) => l.text).join('\n');
  const count = (re) => (all.match(re) ?? []).length;
  const dark = count(/울|눈물|tears?|cry|아프|아파|외로|alone|lonely|그리|이별|한숨|miss|sorry|미안|sad|無|涙/gi);
  const tough = count(/boss|\bbad\b|싫|fight|싸|fire|불태|\bgun|bang|crown|money|\bbow\b|whip|\brun\b|killer|미친|crazy|don'?t care/gi);
  const bright = count(/웃|smile|사랑|love|sweet|달콤|예쁘|cute|baby|happy|행복|설레|sunshine|두근|la la/gi);
  return dark > bright && dark >= tough ? 'dark' : tough > bright ? 'tough' : 'bright';
}

/** A whole song played by rule: every line gets an act at the word that carries it, the hook its own face each time it returns. */
export function improvise({ lyrics = [], beats } = {}) {
  const acts = [];
  const kind = temper(lyrics);
  const pools = POOLS[kind];
  const level = (t) => {
    const e = beats?.energy;
    if (!e?.length) return 1;
    const v = e[Math.min(e.length - 1, Math.max(0, Math.floor(t * beats.fps)))];
    return v < 0.45 ? 0 : v < 0.72 ? 1 : 2;
  };
  const times = new Map(); // how often a line is sung
  for (const l of lyrics) times.set(plain(l.text), (times.get(plain(l.text)) ?? 0) + 1);
  const hook = [...times].filter(([s, n]) => n > 1 && s.length > 3).sort((a, b) => b[1] - a[1])[0]?.[0];
  const seen = new Map(); // how often a word has moved her already
  const last = []; // main feelings of the last acts
  const put = (t, mix, more) => {
    acts.push({ t, mix, ...more });
    last.push(main(mix));
    if (last.length > 3) last.shift();
  };
  const choose = (pool, seed) => {
    for (let i = 0; i < pool.length; i++) {
      const mix = pool[(seed + i) % pool.length];
      if (!last.includes(main(mix))) return mix;
    }
    return pool[seed % pool.length];
  };
  const dance = (from, to) => { // eight beats a face
    const b = beats?.beats ?? [];
    for (let i = b.findIndex((t) => t > from + 0.6); i >= 0 && b[i] < to - 1.2; i += 8) put(b[i], choose(BETWEEN[kind], hash(`${i}`)), { dance: true });
  };
  let free = 0;
  for (const line of lyrics) {
    if (line.t - free > 3.5) dance(free, line.t);
    const words = wordsOf(line);
    const own = plain(line.text) === hook;
    let hits = own ? [] : words.map((w) => ({ w, on: WORDS.findIndex(([re]) => re.test(w.text)) })).filter((h) => h.on >= 0);
    if (!hits.length && !own) { // a phrase of several words
      const on = WORDS.findIndex(([re]) => re.test(line.text));
      if (on >= 0) hits = [{ w: words[0], on }];
    }
    const seed = hash(plain(line.text) || String(line.t));
    const end = line.end ?? line.t + 4;
    const most = end - line.t > LONG ? 2 : 1;
    let n = 0;
    let at = -9;
    for (const { w, on } of hits) {
      if (n >= most || w.t - at < APART) continue;
      const [, ...ways] = WORDS[on];
      const k = seen.get(on) ?? 0;
      seen.set(on, k + 1);
      put((at = w.t), last.includes(main(ways[k % ways.length])) ? choose(ways, k + 1) : ways[k % ways.length], { line: line.n });
      n++;
    }
    if (own) put((at = words[0]?.t ?? line.t), pools[2][hash(hook) % pools[2].length], { line: line.n, hook: true });
    else if (!n) put((at = words[Math.min(words.length - 1, seed % 2)]?.t ?? line.t), choose(pools[level(line.t)], seed), { line: line.n });
    if (n < most && end - at > LONG * 0.8) {
      const w = words.find((q) => q.t > at + Math.max(APART, (end - at) * 0.45));
      if (w && end - w.t > 0.5) put(w.t, choose(pools[level(w.t)], seed >>> 3), { line: line.n });
    }
    free = end;
  }
  const over = beats?.duration ?? free;
  if (over - free > 4) dance(free, over);
  return acts.sort((a, b) => a.t - b.t);
}

/** Runs the acts of one song along its clock. */
export class Score {
  constructor() {
    this.acts = [];
    this.at = 0;
    this.last = -1;
  }

  /** The song as it was heard, and the plan if there is one: { line: number, word, mix, pull } rows, which come line by line. */
  set(music, plan = []) {
    const lines = new Map((music?.lyrics ?? []).map((l) => [l.n, l]));
    const planned = new Set(plan.map((r) => r.line));
    const own = plan.flatMap((r) => {
      const line = lines.get(r.line);
      const words = line && wordsOf(line);
      return words?.length ? [{ ...r, t: words[Math.min(words.length - 1, Math.max(0, r.word ?? 0))].t }] : [];
    });
    const spans = [...lines.values()].filter((l) => planned.has(l.n));
    this.acts = [...own, ...improvise(music).filter((a) => !planned.has(a.line) && !spans.some((l) => a.t >= l.t - 0.2 && a.t < (l.end ?? l.t)))].sort((a, b) => a.t - b.t);
    this.last = -1;
  }

  /** Hands over what has to begin now: an act needs a moment to reach its peak, and `play` hears how many seconds are left to it. */
  step(t, play) {
    if (t < this.last || t > this.last + 1.5) { // another place of the song
      this.at = this.acts.findIndex((a) => a.t > t - 0.4);
      if (this.at < 0) this.at = this.acts.length;
    }
    this.last = t;
    for (let a = this.acts[this.at]; a; a = this.acts[this.at]) {
      const lead = Math.max(0.3, tempo(a.mix).on + 0.22);
      if (a.t - lead > t) return;
      this.at++;
      const next = this.acts[this.at];
      play(a, a.t - t, Math.min(a.hold ?? 6, (next ? next.t - a.t : 6) + 0.1));
    }
  }
}
