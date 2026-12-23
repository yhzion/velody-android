// What she plays while a song is sung: a list of acts, each at the moment of a word. The hands that stage the song write them (op="act");
// wherever there is none yet, a rule reads the words, the sound and the beat, so that she always acts. A song has one heart: what she feels
// underneath turns only where a part of the song begins, and never far. The words colour it.
import { FEELINGS, rise, tempo } from './face.js';

const hash = (s) => [...s].reduce((h, c) => Math.imul(h ^ c.codePointAt(0), 16777619), 2166136261) >>> 0;
const plain = (s) => s.toLowerCase().replace(/\([^)]*\)/g, '').replace(/[^\p{L}\p{N}]+/gu, ' ').trim();

// What she can feel in a song: `leads`, in its quiet, usual and loud parts, and the `colours` that go with them, `deep` as they may be.
// The faces of one heart lie close together: none of them weeps where another one laughs.
const HEARTS = {
  dark: { leads: ['sad', 'longing', 'passion'], colours: ['longing', 'sad', 'tender', 'weary', 'dream', 'resolve', 'pain'], deep: 0.55 },
  bittersweet: { leads: ['dream', 'longing', 'passion'], colours: ['cool', 'tender', 'longing', 'dream', 'resolve', 'passion'], deep: 0.6 }, // sad words to dance to
  bright: { leads: ['bliss', 'joy', 'joy'], colours: ['tender', 'mischief', 'love', 'shy', 'pride', 'awe', 'cool', 'mirth', 'dream', 'passion'], deep: 0.75 },
  tough: { leads: ['cool', 'cool', 'defiance'], colours: ['pride', 'mischief', 'resolve', 'passion', 'defiance', 'cool'], deep: 0.7 },
  easy: { leads: ['cool', 'cool', 'cool'], colours: ['tender', 'dream', 'bliss'], deep: 0.6 }, // nobody knows yet what it is about
};
// Which colours a word may give: those that the heart of the song has.
const CRYING = /울지|tears?\b|cry|crying|눈물|울어|울고|울었|泣|涙/i;
const WORDS = [
  [CRYING, 'sad', 'longing', 'tender'],
  [/웃|smil|laugh|하하|haha|笑/i, 'mirth', 'bliss', 'tender'],
  [/사랑|\blov(e|er|ing|in)\b|♥|愛|恋|好き|좋아/i, 'love', 'tender', 'longing', 'passion'],
  [/싫|미워|hate|짜증|지겨|닥쳐|shut up|嫌/i, 'defiance', 'mischief', 'cool'],
  [/아파|아픈|hurt|pain|broke|break|부서|무너|짓누르|痛/i, 'pain', 'longing', 'passion'],
  [/그리|보고 ?싶|miss you|기다|wait|돌아|come back|会いたい/i, 'longing', 'dream', 'tender'],
  [/무서|두려|scared|afraid|fear|귀신|ghost|怖/i, 'resolve', 'awe', 'longing'],
  [/깜짝|놀라|surpris|갑자기|suddenly|\bwow\b|\boh my\b|\bomg\b|驚/i, 'awe', 'mischief', 'dream'],
  [/꿈|dream|구름|cloud|둥둥|float|夢/i, 'dream', 'awe'],
  [/별|\bstars?\b|하늘|\bsky\b|달빛|moon|반짝|shin(e|ing)|눈부|blind|빛|星|空/i, 'awe', 'dream'],
  [/부끄|수줍|shy|두근|설레|butterfl|blush|ドキ/i, 'shy', 'tender'],
  [/혼자|외로|alone|lonely|empty|텅|한숨|ひとり/i, 'sad', 'weary', 'longing', 'dream'],
  [/지쳐|지친|피곤|tired|졸려|sleep|잠들|자장/i, 'weary', 'dream'],
  [/왜|\bwhy\b|몰라|모르|don'?t know|누구|\bwho\b|뭐|what\b|どうして|なに/i, 'cool', 'longing', 'mischief'],
  [/거짓|\bli(e|ar|es)\b|속여|뻔|fake|pretend|척/i, 'cool', 'defiance', 'sad'],
  [/절대|never|포기|\bno\b|안 ?돼|아니|stop|그만/i, 'resolve', 'defiance', 'pride'],
  [/미친|crazy|미쳐|\bmad\b|wild|몰아|터져|\bboom\b|bang|狂/i, 'passion', 'mirth', 'defiance'],
  [/이겨|이기|\bwin\b|최고|\bbest\b|queen|king|boss|여왕|세상에서|world/i, 'pride', 'resolve'],
  [/비밀|secret|쉿|몰래|속삭|whisper|秘密/i, 'mischief', 'shy', 'cool'],
  [/춤|danc|move|흔들|shake|踊/i, 'cool', 'mirth', 'passion'],
  [/심장|가슴|\bheart|맘|마음|心/i, 'love', 'tender', 'passion'],
  [/달콤|sweet|candy|사탕|honey|baby|cute|귀여|예쁘|pretty|甘|かわい/i, 'mischief', 'shy', 'love', 'tender'],
  [/안녕|good ?bye|\bbye\b|떠나|leave|멀어|さよなら/i, 'longing', 'tender'],
];

// A thing that is named is worn, held or done on that very word: [the word, what she does, how long, whether it suits a sad song].
const THINGS = [
  [/포니테일|ponytail|묶어|묶고/i, '+ribbon', 0, 1], [/립스틱|lip ?stick|lip ?gloss|틴트/i, '+lips #e8174b', 0],
  [/404|new era|뉴에라/i, '+cap:front #1c1d26 #e8323c "404"', 0], [/모자|\bcaps?\b/i, '+cap', 0], [/왕관|\bcrown|\bqueen|\bking\b|princess|공주|여왕/i, '+crown', 0], [/구두|힐\b|\bheels?\b/i, '+heels', 0],
  [/운동화|신발|sneakers|\bshoes?\b|trainers/i, '+trainers', 0], [/날개|\bwings?\b|angel|천사|羽/i, '+wings', 0], [/이어폰|earphone|earbud|playlist|플레이리스트/i, '+earbuds', 0], [/헤드폰|headphone/i, '+headphones', 0],
  [/목걸이|necklace|\bchains?\b/i, '+necklace', 0], [/산타|santa|christmas|크리스마스/i, '+santa', 0], [/우산|umbrella|비가|빗방울|\brain(ing|y)?\b|傘|雨/i, '!umbrella', 7, 1], [/전화|\bphones?\b|wi-?fi|문자|메시지|text me|電話/i, '!phone', 3, 1],
  [/반지|\brings?\b(?! ring)|指輪/i, '!ring', 3, 1], [/카메라|사진|camera|\bphotos?\b|\bpictures?\b|찰칵/i, '!camera', 3, 1], [/편지|\bletters?\b|手紙/i, '!letter', 3.5, 1], [/거울|mirror|鏡/i, '!mirror', 3.5, 1], [/일기|diary/i, '!book:diary', 3.5, 1],
  [/장미|\broses?\b/i, '!rose', 3.5, 1], [/꽃|\bflowers?\b|花/i, '!rose:daisy', 3.5, 1], [/별(?!로)|\bstars?\b|星/i, '!star', 3, 1], [/달빛|\bmoon/i, '!moon', 4, 1], [/심장|\bhearts?\b|하트|ハート/i, '!heart', 2.5], [/체리|cherry|さくらんぼ/i, '!cherry', 3],
  [/슬러시|slush/i, '!slush', 5], [/쌍쌍바|popsicle/i, '!popsicle:twin', 5], [/아이스크림|ice ?cream/i, '!icecream', 4], [/사탕|캔디|cand(y|ies)|lollipop|飴/i, '!lollipop', 3.5], [/커피|coffee/i, '!coffee', 4], [/와인|wine|champagne/i, '!wine', 4], [/케이크|\bcake|birthday|생일/i, '!cake', 3.5],
  [/시계|시간|\bclock|tick.?tock|時計/i, '!clock', 3, 1], [/선물|\bgifts?\b/i, '!gift', 3], [/\bmoney|\bcash|dollar|돈을|돈이/i, '!money', 3], [/풍선|balloon|風船/i, '!balloon', 5], [/불꽃|불타|\bfire|\bflames?\b|burn/i, '!flame', 3], [/열쇠|\bkeys?\b/i, '!key', 3],
  [/나비|butterfl/i, '!butterfly', 4, 1], [/자석|magnet/i, '!magnet', 3], [/안테나|antenna|radar|레이더/i, '!antenna', 3.5], [/백 ?점|백지/i, '!paper:score "100"', 3], [/짐은|suitcase|luggage|baggage/i, '!suitcase', 3.5], [/기타를|guitar/i, '!guitar', 5], [/마이크|\bmic\b/i, '!mic', 4],
  [/악마|devil/i, '!horns', 4], [/고양이|\bcat\b|kitty/i, '!catears', 4], [/토끼|bunny|rabbit/i, '!bunnyears', 4], [/화살|\barrows?\b|cupid/i, '!arrow', 3],
];
// What she comes in when nobody has thought about the song.
const KITS = {
  dark: [['+beret #3a3350', '+scarf #6d7fa8 #e8ecf7'], ['+bucket #4a4038 #8a7560', '+scarf #8a7560 #e8dcc8']],
  bright: [['+ribbon', '+necklace:pearls'], ['+flowercrown', '+hoops:cherry'], ['+starpin', '+hoops:star']],
  tough: [['+cap:back #1d1a26 #c9d2e6', '+choker:spikes', '+hoops'], ['+beanie:long #1d1a26 #e8323c', '+necklace:chain']],
};

const MOST_THINGS = 3;
/** Her looks by rule: a kit from the beginning, and every named thing on its word, one in a line and none twice in a row. */
function props(lyrics, heart, hook) {
  if (!lyrics.length) return [];
  const kits = KITS[heart] ?? KITS[heart === 'easy' ? 'bright' : 'dark'];
  const out = [{ t: Math.max(0.1, Math.min(lyrics[0].t - 0.6, 3)), look: kits[hash(lyrics[0].text) % kits.length], kit: true }];
  const sombre = heart === 'dark' || heart === 'bittersweet';
  const named = (text) => THINGS.find(([re, , , sad]) => (!sombre || sad) && re.test(text));
  let last = '';
  let free = -9;
  for (const line of lyrics) {
    const words = wordsOf(line);
    const w = words.find((q) => named(q.text)) ?? words[0];
    const thing = w && (named(w.text) ?? named(line.text));
    if (!thing || w.t < free || (thing[1] === last && plain(line.text) !== hook)) continue;
    last = thing[1];
    free = w.t + 1.5;
    out.push({ t: w.t, look: [last], hold: thing[2] || undefined, line: line.n });
  }
  const often = new Map(); // what a song names most often, and first, is what it is about: she keeps to that, or it would be a heap of stickers
  for (const { look, kit } of out) if (!kit) often.set(look[0], (often.get(look[0]) ?? 0) + 1);
  const own = new Set([...often].sort((a, b) => b[1] - a[1]).slice(0, MOST_THINGS).map(([name]) => name));
  return out.filter((a) => a.kit || own.has(a.look[0]));
}

/** `joy6 longing4` as a mixture. */
const NEAR = { happy: 'joy', excited: 'joy', hope: 'joy', calm: 'tender', warm: 'tender', shame: 'shy', embarrassed: 'shy', guilt: 'sad', lonely: 'longing', nostalgia: 'longing', hurt: 'pain', angry: 'anger', proud: 'pride', confidence: 'pride', tired: 'weary', laugh: 'mirth' };
export function readFeel(said) {
  const mix = {};
  for (const [, word, n] of String(said ?? '').matchAll(/([a-z]+)\s*:?\s*(\d*\.?\d+)?/gi)) {
    const name = word.toLowerCase();
    const known = FEELINGS.includes(name) ? name : NEAR[name] ?? FEELINGS.find((f) => f.length > 3 && f.slice(0, 4) === name.slice(0, 4)); // dreaming, mischievous
    if (known) mix[known] = n === undefined ? 0.8 : +n >= 1 ? Math.min(10, +n) / 10 : +n;
  }
  return Object.keys(mix).length ? mix : null;
}
const APART = 2.4; // seconds between two acts at least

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

/** The heart of a song, from what its words speak of and how it sounds (track["taste"] of taste.py). */
export function heartOf({ lyrics = [], taste } = {}) {
  const all = lyrics.map((l) => l.text).join('\n');
  const count = (re) => (all.match(re) ?? []).length;
  const dark = count(/울|눈물|tears?|cry|아프|아파|외로|alone|lonely|그리|이별|한숨|miss|sorry|미안|sad|無|涙/gi);
  const tough = count(/boss|\bbad\b|싫|fight|싸|fire|불태|\bgun|bang|crown|money|\bbow\b|whip|\brun\b|killer|미친|crazy|don'?t care/gi);
  const bright = count(/웃|smile|사랑|love|sweet|달콤|예쁘|cute|baby|happy|행복|설레|sunshine|두근|la la/gi);
  const sound = taste?.mood;
  if (!sound && !dark && !tough && !bright) return 'easy';
  if (dark > bright && dark >= tough) return sound && (sound.valence > 0.5 || (taste.dance > 0.7 && sound.arousal > 0.5)) ? 'bittersweet' : 'dark';
  if (tough > bright) return 'tough';
  return sound && sound.valence < 0.35 ? 'bittersweet' : 'bright';
}

/** A whole song played by rule: every line gets an act at the word that carries it, the hook its own face each time it returns. */
export function improvise(music = {}, heart = heartOf(music)) {
  const { lyrics = [], beats } = music;
  const { leads, colours, deep } = HEARTS[heart];
  const over = beats?.duration ?? (lyrics.at(-1)?.end ?? 0);
  const starts = beats?.sections?.length ? beats.sections : [0];
  const loud = starts.map((from, k) => {
    const part = beats?.energy?.slice(Math.floor(from * beats.fps), Math.ceil((starts[k + 1] ?? over) * beats.fps)) ?? [];
    return part.length ? part.reduce((s, v) => s + v, 0) / part.length : 0.5;
  });
  const order = [...loud].sort((a, b) => a - b);
  const [quiet, high] = [order[Math.floor(order.length * 0.25)], order[Math.floor(order.length * 0.66)]];
  /** 0 in the quiet parts of the song, 2 in the loud ones. */
  const level = (t) => {
    const v = loud[Math.max(0, starts.findLastIndex((from) => from <= t + 0.3))];
    return high - quiet < 0.05 ? 1 : v >= high ? 2 : v <= quiet ? 0 : 1;
  };
  const times = new Map(); // how often a line is sung
  for (const l of lyrics) times.set(plain(l.text), (times.get(plain(l.text)) ?? 0) + 1);
  const hook = [...times].filter(([s, n]) => n > 1 && s.length > 3).sort((a, b) => b[1] - a[1])[0]?.[0];
  const acts = [];
  let last = []; // the colours of the two acts before
  let again = 0; // how often the hook has just been sung in a row: its answer comes in between
  /** A face at a time: the feeling of that part of the song, and a colour on it, one of `some` or whichever comes. */
  const put = (t, some, seed, more, l = level(t)) => {
    const lead = leads[l];
    const free = colours.filter((c) => c !== lead && (more.hook || !last.includes(c)));
    const fit = free.filter((c) => some.includes(c));
    const from = fit.length ? fit : free;
    const colour = from[seed % from.length];
    last = [last.at(-1), colour];
    acts.push({ t, mix: { [lead]: 0.7 + 0.1 * l, ...(colour && { [colour]: deep * (0.85 + 0.1 * (seed % 4)) }) }, ...more });
  };
  const dance = (from, to) => { // sixteen beats a face; nobody sings, so her mouth is not wide open
    const b = beats?.beats ?? [];
    for (let i = b.findIndex((t) => t > from + 0.6); i >= 0 && b[i] < to - 1.2; i += 16) put(b[i], [], hash(`${i}`), { dance: true }, Math.min(1, level(b[i])));
  };
  const seen = new Map(); // how often a word has moved her already
  let free = 0;
  put(0.1, [], hash(plain(lyrics[0]?.text ?? '')), { dance: true }, Math.min(1, level(0.1)));
  for (const line of lyrics) {
    if (line.t - free > 3.5) dance(free, line.t);
    const words = wordsOf(line);
    free = line.end ?? line.t + 4;
    if (!words.length) continue;
    const seed = hash(plain(line.text) || String(line.t));
    if (plain(line.text) === hook) {
      if (words[0].t - acts.at(-1).t >= APART) put(words[0].t, [], hash(hook) + again++, { line: line.n, hook: true }, 2);
      continue;
    }
    again = 0;
    let w = words.find((q) => WORDS.some(([re]) => re.test(q.text)));
    const [re, ...ways] = WORDS.find(([one]) => one.test(w?.text ?? line.text)) ?? []; // a word, or a phrase of several
    w ??= words[re ? 0 : Math.min(words.length - 1, seed % 2)];
    if (w.t - (acts.at(-1)?.t ?? -9) < APART) continue;
    const k = seen.get(re) ?? 0;
    if (re) seen.set(re, k + 1);
    put(w.t, ways, re ? k : seed, { line: line.n, crying: re === CRYING });
  }
  if (over - free > 4) dance(free, over);
  if (heart === 'dark') { // tears once in a song, and only when it speaks of them: at the last time where it is loudest
    const cries = acts.filter((a) => a.crying);
    const peak = cries.findLast((a) => level(a.t) === 2) ?? cries.at(-1);
    if (peak) peak.mix = { grief: 0.85, [leads[level(peak.t)]]: 0.5 };
  }
  return [...acts, ...props(lyrics, heart, hook)].sort((a, b) => a.t - b.t);
}

/** Acts as rows, for few words: `7:3 joy6 longing4 | +cap:front #4a2c23, -scarf | #hex #hex #hex`. In front stands the line and the word in it,
 *  counted from 1, or `t12.5` seconds; then what she feels, what changes in her looks, her tint. Empty parts and ends may be left out. */
export function readRows(text) {
  const out = [];
  const said = String(text).split(/[\n\r]+/).flatMap((l) => /^\s*\|/.test(l) // some write a table of it
    ? [l.replace(/^\s*\|\s*([^\s|]+)\s*\|/, '$1 ').replace(/\|\s*$/, '')] : l.split(/(?<=.)(?=\s\d+:\d+\s+[a-z|])/));
  for (const row of said) {
    const m = /^\s*(t\d+(?:\.\d+)?|\d+(?::\d+)?)\s*([^|]*)(?:\|([^|]*))?(?:\|([^|]*))?$/.exec(row);
    if (!m) continue;
    const [, at, feel, look = '', tint = ''] = m;
    out.push({ at: at[0] === 't' ? `t:${at.slice(1)}` : `word:${at.includes(':') ? at : `${at}:1`}`, feel, look: look.split(/[,;]/).map((s) => s.trim()).filter(Boolean), tint: tint.match(/#[0-9a-f]{6}/gi) ?? [] });
  }
  return out;
}

const EARLY = 12; // s before it is worn a thing is drawn
/** Runs the acts of one song along its clock. */
export class Score {
  constructor() {
    this.acts = [];
    this.at = 0;
    this.ahead = 0; // up to which act the looks have been drawn
    this.last = -1;
    this.through = -Infinity; // the song time up to which acts have been handed over
    this.song = null; // whose heart it is
    this.heart = null;
    this.over = 0; // when the song ends
  }

  /** The song as it was heard, and the acts of its plan: { at: a time of the song, mix, look, tint, hold }. `when` reads such a time in
   *  seconds; the plan comes piece by piece, and the rule fills whatever it says nothing about. */
  set(music, plan = [], when = (at) => at) {
    const time = (at) => { // `word:7:3` is the third word of line 7, when it is sung
      const [, n, k] = /^word:(\d+):(\d+)$/.exec(at) ?? [];
      const line = n && music?.lyrics?.find((l) => l.n === +n);
      const words = line && wordsOf(line);
      return n ? words && words[Math.max(0, Math.min(words.length, +k) - 1)].t : when(at);
    };
    const own = plan.map((a) => ({ ...a, t: time(a.at) })).filter((a) => Number.isFinite(a.t));
    const taken = new Set((music?.lyrics ?? []).filter((l) => own.some((a) => a.t >= l.t - 0.3 && a.t < (l.end ?? l.t + 3))).map((l) => l.n));
    const free = (a) => !taken.has(a.line) && !own.some((o) => Math.abs(o.t - a.t) < 1.2) && !(own.length && a.kit); // whoever plans dresses her, too
    const felt = own.filter((a) => a.mix).sort((a, b) => a.t - b.t);
    const between = (a) => { // the plan knows the song: what it leaves open stays in the feeling around it
      const next = felt.findIndex((o) => o.t > a.t);
      const [was, will] = [felt[next < 0 ? felt.length - 1 : next - 1], felt[next]];
      if (!a.mix || !felt.length) return a;
      const mix = {};
      for (const [o, k] of [[was, 0.75], [will, 0.4]]) for (const name in o?.mix) mix[name] = Math.max(mix[name] ?? 0, o.mix[name] * k);
      return { ...a, mix, pull: undefined };
    };
    if (this.song !== music?.id) [this.song, this.heart] = [music?.id, null];
    const heart = this.heart ?? heartOf(music);
    if (music?.lyrics?.length && music.taste) this.heart = heart; // now it is known, and stays the same to the end
    this.over = music?.beats?.duration ?? music?.duration ?? 0;
    this.acts = [...own, ...improvise(music, heart).filter(free).map(between)].sort((a, b) => a.t - b.t);
    this.seek(this.through);
  }

  /** Hands the looks of the next seconds to `prepare`, each once, with the seconds that are left. */
  early(t, prepare) {
    for (; this.ahead < this.acts.length && this.acts[this.ahead].t < t + EARLY; this.ahead++) {
      const { look, t: at } = this.acts[this.ahead];
      if (look?.length) prepare(look, Math.max(0, at - t));
    }
  }

  seek(after) {
    this.through = after;
    this.at = this.acts.findIndex((a) => a.t > after);
    if (this.at < 0) this.at = this.acts.length;
    this.ahead = this.at;
  }

  /** What she has on at a time: every look that was put on before it and not taken off. */
  worn(t) {
    const on = new Map();
    for (const a of this.acts) {
      if (a.t > t) break;
      for (const l of a.look ?? []) {
        const [, op, name] = typeof l === 'string' ? /^(.)([a-z0-9]+)/i.exec(l) ?? [] : [0, l.op, l.name];
        if (op === '+') {
          on.delete(name);
          on.set(name, l);
        } else if (op === '-') on.delete(name);
      }
    }
    return [...on.values()];
  }

  /** Hands over what has to begin now: an act needs a moment to reach its peak, and `play` hears how many seconds are left to it. */
  step(t, play) {
    if (t < this.last || t > this.last + 1.5) { // another place of the song
      this.seek(t - 0.4);
      const was = this.acts.slice(0, this.at).findLast((a) => a.mix); // she comes with the feeling of this place, not with a smile of her own
      const next = this.acts.slice(this.at).find((a) => a.mix);
      play({ look: this.worn(t - 0.4), mix: was?.mix, whole: true }, 0, next ? next.t - t + 0.1 : 4);
    }
    this.last = t;
    for (let a = this.acts[this.at]; a; a = this.acts[this.at]) {
      const lead = a.mix ? Math.max(0.3, rise(tempo(a.mix).on) + 0.22) : 0.3;
      if (a.t - lead > t) return;
      this.at++;
      this.through = a.t;
      const next = this.acts.slice(this.at).find((n) => n.mix);
      play(a, a.t - t, a.hold ?? (next ? next.t - a.t + 0.1 : Math.max(6, this.over - a.t))); // it stays until the next: between two feelings there is no other face
    }
  }
}
