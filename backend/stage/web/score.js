// What she plays while a song is sung: a list of acts, each at the moment of a word. The hands that stage the song write them (op="act");
// wherever there is none yet, a rule reads the words, the loudness and the beat, so that she always acts.
import { FEELINGS, rise, tempo } from './face.js';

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

// A thing that is named is worn, held or done on that very word: [the word, what she does, how long, whether it suits a sad song].
const THINGS = [
  [/포니테일|ponytail|묶어|묶고/i, '+ponytail:high', 0, 1], [/립스틱|lip ?stick|lip ?gloss|틴트/i, '+lips #e8174b', 0], [/선글라스|sunglass|shades\b/i, '+sunglasses', 0], [/안경|\bglasses/i, '+glasses', 0],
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
  dark: [['+long:straight #2b2230', '+scarf #6d7fa8 #e8ecf7'], ['+bob:side #2b2230', '+coat #8a7560 #3b2c22']],
  bright: [['+twintails:high #6b3a2a #ff5f8f', '+dress #ff7ab0'], ['+long:bangs #4a2c23', '+overalls'], ['+bob:bangs #5a3327', '+ribbon', '+stripes']],
  tough: [['+ponytail:sleek #1d1a26 #c9d2e6', '+jacket:leather', '+hoops'], ['+braids:two #1d1a26 #e8323c', '+hoodie #2a2536', '+necklace:chain']],
};

const MOST_THINGS = 3;
/** Her looks by rule: a kit from the beginning, and every named thing on its word, one in a line and none twice in a row. */
function props(lyrics, kind, hook) {
  if (!lyrics.length) return [];
  const kits = KITS[kind];
  const out = [{ t: Math.max(0.1, Math.min(lyrics[0].t - 0.6, 3)), look: kits[hash(lyrics[0].text) % kits.length], kit: true }];
  const named = (text) => THINGS.find(([re, , , sad]) => (kind !== 'dark' || sad) && re.test(text));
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
  return [...acts, ...props(lyrics, kind, hook)].sort((a, b) => a.t - b.t);
}

/** Acts as rows, for few words: `7:3 joy6 longing4 | +ponytail:high #4a2c23, -cap | #hex #hex #hex`. In front stands the line and the word in it,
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
    this.acts = [...own, ...improvise(music).filter(free).map(between)].sort((a, b) => a.t - b.t);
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
      play({ look: this.worn(t - 0.4), whole: true }, 0, 4);
    }
    this.last = t;
    for (let a = this.acts[this.at]; a; a = this.acts[this.at]) {
      const lead = a.mix ? Math.max(0.3, rise(tempo(a.mix).on) + 0.22) : 0.3;
      if (a.t - lead > t) return;
      this.at++;
      this.through = a.t;
      const next = this.acts.slice(this.at, this.at + 4).find((n) => n.mix);
      play(a, a.t - t, a.hold ?? (next ? Math.min(6, next.t - a.t + 0.1) : 6));
    }
  }
}
