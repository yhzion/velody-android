// What Velody promises as an actress: mixtures of emotions keep what each of them brings, her brows can be seen at any time, her mouth
// sings the vowels of the line, and she acts at the moment of the word.
//   node tools/stage/charactertest.mjs [test ...]     (exit code 1 when one fails; WEB=dir tests another copy of the page)
import assert from 'assert';
import { createRequire } from 'module';
import { createServer } from 'http';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
const require = createRequire(import.meta.url);
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const CHROME = '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome';
const WEB = path.resolve(process.env.WEB || path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web'));
const wanted = process.argv.slice(2);
const { blend, FEELINGS, KEY, KEYS, lipsAt, mouthOf, REST } = await import(`${WEB}/face.js`);
const { improvise, readFeel, readRows, Score, wordsOf } = await import(`${WEB}/score.js`);
const { artOf, drawn, PIECES, readLook, tailored } = await import(`${WEB}/wardrobe.js`);

const face = (mix) => blend(mix, new Float64Array(KEYS.length));
const line = (n, t, text, step = 0.2) => {
  const size = [...text.replace(/\s/g, '')].length;
  return { n, t, end: t + size * step, text, chars: Array.from({ length: size }, (_, i) => t + i * step) };
};
const beats = { tempo: 120, beats: Array.from({ length: 160 }, (_, i) => i * 0.5), downbeatPhase: 0, sections: [0, 40], fps: 10, duration: 80, ...Object.fromEntries(['bass', 'energy', 'mid', 'high', 'onset', 'vocal'].map((k) => [k, Array(800).fill(0.6)])) };
const SONG = { id: 'song', duration: 80, beats, lyrics: [line(0, 10, '거울에 비춘 나는'), line(1, 13, '눈물이 나는 걸'), line(2, 16, '사랑한다고 말해줘'), line(3, 20, '이 밤을 달려가'), line(4, 23, '눈물이 멈추지 않아'), line(5, 26, '사랑한다고 말해줘'), line(6, 60, '마지막 노래')] };

const server = createServer((q, r) => {
  const name = path.normalize(q.url.split('?')[0]);
  const at = WEB + (name === '/' ? '/index.html' : name);
  if (!fs.existsSync(at)) return r.writeHead(404).end();
  r.setHeader('content-type', { '.html': 'text/html', '.js': 'text/javascript' }[path.extname(at)] ?? 'application/octet-stream').end(fs.readFileSync(at));
});
await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
const browser = await chromium.launch({ executablePath: CHROME, headless: true, args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization'] });
async function open() {
  const page = await browser.newPage({ viewport: { width: 475, height: 751 }, deviceScaleFactor: 2 });
  page.errors = [];
  page.on('pageerror', (e) => page.errors.push(String(e.stack || e).slice(0, 600)));
  await page.goto(`http://127.0.0.1:${server.address().port}/?app=1`);
  await page.waitForFunction(() => window.__stage?.velodies.get('velody').painter.mask?.ready());
  await page.waitForTimeout(600);
  return page;
}

const tests = {
  'a smile through tears keeps the smile and the tears'() {
    const m = face({ joy: 0.85, grief: 0.7 });
    assert(m[KEY.cornerL] > 0.6, 'the mouth no longer smiles');
    assert(m[KEY.tear] > 0.5, 'the tears are gone');
    assert(m[KEY.inL] > 0.5 && m[KEY.outL] < 0, 'the brows are not sad');
    const l = face({ anger: 0.9, love: 0.9 });
    assert(l[KEY.heart] > 0.62 && l[KEY.inL] < -0.4, 'angry but in love is only one of them');
  },
  'every pair of emotions is a face of its own'() {
    const all = [];
    for (const [i, a] of FEELINGS.entries()) for (const b of FEELINGS.slice(i + 1)) all.push([`${a}+${b}`, face({ [a]: 0.8, [b]: 0.7 })]);
    assert.equal(all.length, 276);
    for (const [i, [name, a]] of all.entries()) for (const [other, b] of all.slice(i + 1)) assert(Math.sqrt(a.reduce((s, v, k) => s + (v - b[k]) ** 2, 0)) > 0.25, `${name} is ${other}`);
  },
  'a weak feeling stays near her own face'() {
    const [weak, full] = [face({ anger: 0.2 }), face({ anger: 1 })];
    const far = (m) => Math.hypot(...m.map((v, i) => v - REST[i]));
    assert(far(weak) < far(full) * 0.3);
  },
  'the mouth sings the vowels of the line'() {
    assert.deepEqual(['마', '우', '이', '와', '밥'].map((c) => { const m = mouthOf(c); return [m.before, m.vowels, m.after]; }), [[true, 'a', false], [false, 'u', false], [false, 'i', false], [false, 'oa', false], [true, 'a', true]]);
    assert.deepEqual(['か', 'も', 'ん', 'フ', 'ば', 'ら'].map((c) => mouthOf(c).vowels), ['a', 'o', 'm', 'u', 'a', 'a']);
    const l = line(0, 5, '마 우', 0.5);
    assert.equal(lipsAt(l, 4.93).jaw, 0, 'the lips do not close before an m');
    assert(lipsAt(l, 5.2).jaw > 0.7, 'a is not open');
    assert(lipsAt(l, 5.7).round > 0.9, 'u is not round');
    assert.equal(lipsAt(l, 7).k, 0, 'she sings on after the line');
  },
  'every line is acted at one of its words'() {
    const acts = improvise(SONG).filter((a) => a.mix);
    for (const l of SONG.lyrics) {
      const own = acts.filter((a) => a.line === l.n);
      assert(own.length, `nothing happens at "${l.text}"`);
      for (const a of own) assert(wordsOf(l).some((w) => Math.abs(w.t - a.t) < 1e-6), 'an act beside every word');
    }
    acts.slice(1).forEach((a, i) => a.hook || assert.notDeepEqual(a.mix, acts[i].mix, `the same face twice at ${a.t}`));
    const hooks = acts.filter((a) => a.hook);
    assert.equal(hooks.length, 2);
    assert.deepEqual(hooks[0].mix, hooks[1].mix, 'the hook has no face of its own');
    acts.slice(1).forEach((a, i) => assert(a.t - acts[i].t <= 10, `${a.t - acts[i].t} s without anything new`));
    assert(acts[0].t < 5 && acts.at(-1).t > 70, 'she stands still while nobody sings');
  },
  'a song has one heart: she neither laughs where she wept nor weeps at every tear'() {
    const said = ['눈물이 나는 걸', '웃어 줘 smile', '사랑해 내 사랑', 'cry cry cry', '깜짝 놀라', '싫어 정말', '외로워 혼자', '두근두근 설레', 'tears on my face', '춤을 춰 baby', '아파 아파', '울지 마'];
    const lyrics = said.concat(said).map((text, i) => line(i, 4 + i * 3, text));
    const sound = (valence, dance) => ({ mood: { valence, arousal: 0.6, words: [] }, dance });
    const sections = [0, 20, 38, 60];
    const energy = Array.from({ length: 800 }, (_, i) => [0.3, 0.9, 0.5, 0.95][sections.findLastIndex((s) => s * 10 <= i)]);
    for (const [name, taste, words, most] of [['a sad song', sound(0.2, 0.2), said, 1], ['sad words to dance to', sound(0.8, 1), said, 0], ['words alone', undefined, said, 1], ['a bright song', sound(0.8, 1), ['love love baby happy smile'], 0]]) {
      const s = new Score();
      s.set({ id: name, beats: { ...beats, sections, energy }, taste, lyrics: words === said ? lyrics.map((l) => ({ ...l, text: l.text })).concat(line(90, 77, '눈물 눈물 울어 외로워 아파')) : lyrics.map((l, i) => (i % 3 ? l : { ...line(l.n, l.t, words[0], 0.1) })) });
      let [is, next, up, down, bouts, wept] = [null, null, -99, -99, 0, false];
      for (let t = 0; t < 78; t += 0.1) {
        s.step(t, (a, wait, hold) => { if (a.mix) next = { m: face(a.mix), from: t + wait, to: t + Math.max(0, wait) + hold }; });
        if (next && t >= next.from - 0.3) [is, next] = [next, null];
        assert(is ? t <= is.to + 0.2 : t < 1, `${name}: at ${t.toFixed(1)} she feels nothing and smiles by herself`);
        if (!is) continue;
        const corner = (is.m[KEY.cornerL] + is.m[KEY.cornerR]) / 2;
        if (corner > 0.5) up = t;
        if (corner < -0.25) down = t;
        assert(Math.abs(up - down) > 6 || up < 0 || down < 0, `${name}: from weeping to smiling at ${t.toFixed(1)}`);
        const tears = is.m[KEY.tear] > 0.3;
        bouts += tears && !wept;
        wept = tears;
      }
      assert(bouts <= most, `${name}: tears ${bouts} times`);
    }
  },
  'her heart is known when the words and the sound are, and then stays'() {
    const s = new Score();
    s.set({ ...SONG, lyrics: [] });
    assert.equal(s.heart, null);
    s.set({ ...SONG, taste: { mood: { valence: 0.1, arousal: 0.2 }, dance: 0.1 } });
    const was = s.heart;
    assert(was);
    s.set({ ...SONG, taste: { mood: { valence: 0.9, arousal: 0.9 }, dance: 1 } });
    assert.equal(s.heart, was, 'a second hearing turns her round in the middle of the song');
  },
  'a plan takes the place of the rule line by line, at the word it names'() {
    const s = new Score();
    s.set(SONG, [{ at: wordsOf(SONG.lyrics[1])[2].t, line: 1, mix: { pride: 1 } }]);
    assert.deepEqual(s.acts.filter((a) => a.line === 1).map((a) => [a.t, a.mix]), [[wordsOf(SONG.lyrics[1])[2].t, { pride: 1 }]]);
    assert(s.acts.some((a) => a.line === 2), 'the lines without a plan are empty');
    const seen = [];
    for (let t = 9; t < 30; t += 1 / 60) s.step(t, (a, wait) => a.whole || seen.push([a, t + wait]));
    assert(seen.length > 5);
    for (const [a, at] of seen) assert(Math.abs(a.t - at) < 1e-6);
    const before = seen.length;
    for (const t of [12.9, 13.2, 13.5]) s.step(t, (a) => a.whole || seen.push([a]));
    assert(seen.length > before && seen.at(-1)[0].t < 14.1, 'after going back in the song she waits');
  },
  async 'her brows can be seen at rest'() {
    const page = await open();
    const seen = await page.evaluate(async () => {
      const v = __stage.velodies.get('velody');
      v.blinkAt = 1e9;
      await new Promise((r) => setTimeout(r, 300));
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      const c = Object.assign(document.createElement('canvas'), { width: v.painter.canvas.width, height: v.painter.canvas.height });
      const ctx = c.getContext('2d');
      v.painter.paint();
      ctx.drawImage(v.painter.canvas, 0, 0);
      const dark = (x, y) => {
        const p = ctx.getImageData(Math.round((v.at.x + (v.headM[0] * x + v.headM[2] * y) - v.painter.box.x) * v.painter.dpr), Math.round((v.at.y + (v.headM[1] * x + v.headM[3] * y) - v.painter.box.y) * v.painter.dpr), 1, 1).data;
        return p[3] > 200 && p[0] + p[1] + p[2] < 260;
      };
      return [0, 1].map((s) => dark((v.face[40 + s * 4] + v.face[42 + s * 4]) / 2, (v.face[41 + s * 4] + v.face[43 + s * 4]) / 2 - 2.6));
    });
    assert.deepEqual(seen, [true, true]);
    assert.deepEqual(page.errors, []);
    await page.close();
  },
  async 'a feeling peaks at the moment asked for and goes again'() {
    const page = await open();
    const r = await page.evaluate(({ corner }) => {
      const v = __stage.velodies.get('velody');
      const seen = [];
      let t = v.time;
      const zero = t + 1;
      v.feel({ anger: 1 }, { at: zero, hold: 1 });
      for (let i = 0; i < 300; i++) {
        t += 1 / 60;
        v.frame(t, 1 / 60, __stage.sig);
        seen.push([t - zero, v.pose[corner]]);
      }
      return seen;
    }, { corner: KEY.inL });
    const at = (t) => r.reduce((a, b) => (Math.abs(b[0] - t) < Math.abs(a[0] - t) ? b : a))[1];
    assert(Math.abs(at(-0.45)) < 0.25, 'angry too early');
    assert(at(0.02) < -0.75, `at the word her brows are only at ${at(0.02)}`);
    assert(Math.abs(at(3.5)) < 0.15, 'it never goes');
    await page.close();
  },
  async 'a song without a plan makes her act'() {
    const page = await open();
    await page.evaluate((song) => {
      __stage.handle({ type: 'data', key: 'music', value: song });
      const zero = performance.now() - 9000;
      const tell = () => velody.receive({ type: 'music', id: 'song', position: performance.now() - zero, playing: true });
      tell();
      setInterval(tell, 250);
      window.seen = [];
      const v = __stage.velodies.get('velody');
      const feel = v.feel;
      v.feel = function (mix, how) { window.seen.push([(performance.now() - zero) / 1000, how.at - v.time, mix]); feel.call(this, mix, how); };
    }, SONG);
    await page.waitForTimeout(5200);
    const seen = await page.evaluate(() => window.seen);
    assert(seen.length >= 2, `${seen.length} acts in five seconds`);
    const due = improvise(SONG).filter((a) => a.mix).map((a) => a.t);
    for (const [t, wait] of seen.slice(1)) assert(Math.min(...due.map((d) => Math.abs(d - t - wait))) < 0.05, `an act ${t + wait} that is on no word`); // the first is the feeling of the place she comes in at
    assert.deepEqual(page.errors, []);
    await page.close();
  },
  'a named thing comes on its word, and stays only when it is worn'() {
    const song = { ...SONG, lyrics: [line(0, 4, '너에게 갈게'), line(1, 8, 'Sneakers 신어봐'), line(2, 12, '갑자기 우산 하나'), line(3, 16, '너와 나')] };
    const at = (name) => improvise(song).find((a) => a.look?.some((l) => l.includes(name)));
    assert.equal(at('trainers').t, wordsOf(song.lyrics[1])[0].t);
    assert.equal(at('umbrella').t, wordsOf(song.lyrics[2])[1].t);
    const s = new Score();
    s.set(song);
    assert(s.worn(17).some((l) => l.startsWith('+trainers')));
    assert(!s.worn(17).some((l) => l.includes('umbrella')));
  },
  'she has no hair, no clothes and nothing over her eyes, and what she comes in is all there'() {
    for (const l of ['+ponytail:high', '+pigtails', '+bun', '+bob', '+glasses:round', '+sunglasses', '+mask', '+hoodie', '+dress:gown', '+suit', '+coat', '+cape']) assert.equal(readLook(l), null, l);
    const said = ['포니테일 묶어', '안경을 벗고', 'sunglasses on', '사랑해', '눈물이 나', 'fight for it'];
    for (const text of said) for (const a of improvise({ ...SONG, lyrics: [line(0, 4, text), line(1, 8, text)] })) for (const l of a.look ?? []) assert(readLook(l), l);
  },
  'by rule a song has three things at most, those that it names most often'() {
    const said = ['우산', '전화', '우산', '커피', '열쇠', '시계', '우산', '전화', '케이크'];
    const song = { ...SONG, lyrics: said.map((w, n) => line(n, 4 + n * 4, `너의 ${w} 하나`)) };
    const own = new Set(improvise(song).filter((a) => a.look?.length && !a.kit).map((a) => a.look[0]));
    assert.equal(own.size, 3);
    assert([...own].some((l) => l.includes('umbrella')) && [...own].some((l) => l.includes('phone')));
  },
  'a plan is read however a model lays out its rows'() {
    const rows = readRows('IDEA: a cap\n| t | feel | look |\n|---|---|---|\n| 2:3 | joy7 cool4 | cap:front "404", -scarf | #112233 |\n4 | +phone\n5:1 sad6 |');
    assert.deepEqual(rows.map((r) => r.at), ['word:2:3', 'word:4:1', 'word:5:1']);
    assert.deepEqual(rows[0].tint, ['#112233']);
    assert.deepEqual(rows[0].look.map((l) => readLook(l)).map((l) => l.op + l.name + l.text), ['+cap404', '-scarf']);
    assert.equal(readLook(rows[1].look[0]).op, '!', 'what she holds goes again');
    assert.deepEqual([readLook('+tiara #ffcf3f'), readLook('+cap:sideways')].map((l) => [l.name, l.way]), [['crown', 'tiara'], ['cap', undefined]]);
    assert.deepEqual(readFeel('dreaming6 lonely4'), { dream: 0.6, longing: 0.4 });
  },
  async 'what she feels about an answer shows with her first word'() {
    const page = await open();
    const r = await page.evaluate(async () => {
      const v = window.__stage.velodies.get('velody');
      const later = (s) => new Promise((ok) => setTimeout(ok, s * 1000));
      const say = (state) => velody.receive({ type: 'voice', state, voice: state === 'speaking' ? 0.4 : 0, mic: 0 });
      say('thinking');
      __stage.handle({ type: 'cue', stream: 'q1', xml: '<cue op="velody" id="velody" place="0.3 0.4 0.4 0.4" mood="calm" feel="joy8" gesture="nod"></cue>' });
      await later(0.5);
      const before = v.feeling.is?.mix ?? null;
      say('speaking');
      let nod = 0;
      for (let i = 0; i < 30; i++) {
        await later(1 / 60);
        nod = Math.max(nod, Math.abs(v.nod.x));
      }
      const during = v.feeling.is?.mix ?? null;
      v.feeling.is = null;
      __stage.handle({ type: 'cue', stream: 'q1', xml: '<cue op="velody" id="velody" place="0.3 0.5 0.4 0.4" mood="calm" feel="joy8" gesture="nod"></cue>' });
      await later(0.5);
      return { before, during, nod, again: v.feeling.is?.mix ?? null };
    });
    assert.equal(r.before, null, 'her face tells it while she still thinks');
    assert.deepEqual(r.during, { joy: 0.8 });
    assert(r.nod > 0.05, `she does not nod: ${r.nod}`);
    assert.equal(r.again, null, 'a new place is no new feeling');
    assert.deepEqual(page.errors, []);
    await page.close();
  },
  'what a plan leaves open stays in the feeling around it'() {
    const s = new Score();
    s.set(SONG, [{ at: 'word:0:1', mix: { joy: 0.8 } }, { at: 'word:2:1', mix: { pride: 0.6 } }]);
    const open = s.acts.filter((a) => a.line === 1 && a.mix);
    assert(open.length, 'nobody acts the line that the plan says nothing about');
    for (const a of open) assert.deepEqual(Object.keys(a.mix).sort(), ['joy', 'pride']);
  },
  'every ready piece is drawn, and nothing but strokes gets in'() {
    for (const [name, p] of Object.entries(PIECES)) for (const way of typeof p.art === 'string' ? [''] : Object.keys(p.art)) assert(drawn(artOf(p, way), p.box, p.c), `${name} ${way} is not in the notation`);
    assert.deepEqual(readLook('+cap:back #222222 #e8323c "404"'), { op: '+', name: 'cap', way: 'back', colors: ['#222222', '#e8323c'], pattern: '', text: '404' });
    assert.equal(readLook('+rocketship'), null);
    assert(tailored({ name: 'radar', art: 'a o 0 0 20|lb2 M0 0L14 -14', c: ['#33ff88'] }));
    for (const art of ['a M0 0"/><script>x</script>', 'a url(http://x)', '<svg/>', 'z M0 0L4 4', Array(30).fill('a o 0 0 3').join('|')]) assert.equal(tailored({ name: 'bad', art, c: ['#ffffff'] }), null, art);
    assert(!drawn('a t 0 0 9', [0, 0, 9, 9], ['#ffffff'], { text: '<b>&"' }).includes('<b>'));
  },
  async 'an act of the plan dresses her on its word, and the song takes it off again'() {
    const page = await open();
    const cue = (xml) => ({ type: 'cue', stream: 'song', xml });
    await page.evaluate(({ song, cues }) => {
      __stage.handle({ type: 'data', key: 'music', value: song });
      for (const c of cues) __stage.handle(c);
      const zero = performance.now() - 8000;
      const tell = () => velody.receive({ type: 'music', id: 'song', position: performance.now() - zero, playing: true });
      tell();
      window.telling = setInterval(tell, 250);
      const v = __stage.velodies.get('velody');
      window.come = {};
      const look = () => {
        for (const w of v.wardrobe.worn) if (w.k > 0.5) window.come[w.name] ??= (performance.now() - zero) / 1000;
        requestAnimationFrame(look);
      };
      look();
    }, { song: SONG, cues: [cue('<cue op="piece" id="radar" at="front" colors="#33ff88">a o 0 0 20|lb2 M0 0L14 -14</cue>'), cue('<cue op="act" id="a1" at="t:10.4" feel="cool8 joy3" look="+cap:back #222222 #e8323c; !radar" hold="1"/></cue>')] });
    await page.waitForTimeout(4000);
    const { come, now } = await page.evaluate(() => ({ come: window.come, now: __stage.velodies.get('velody').wardrobe.worn.filter((w) => w.gone == null).map((w) => w.name) }));
    assert(Math.abs(come.cap - 10.4) < 0.12, `the cap comes at ${come.cap}`);
    assert(Math.abs(come.radar - 10.4) < 0.2, `her own piece comes at ${come.radar}`);
    assert.deepEqual(now, ['cap'], 'what was for a moment is still there');
    await page.evaluate(() => { clearInterval(window.telling); __stage.handle({ type: 'moment', id: 'm' }); });
    await page.waitForTimeout(1100);
    assert.equal(await page.evaluate(() => __stage.velodies.get('velody').wardrobe.worn.length), 0, 'she keeps the costume of the last song');
    assert.deepEqual(page.errors, []);
    await page.close();
  },
};

let failed = 0;
for (const [name, test] of Object.entries(tests)) {
  if (wanted.length && !wanted.some((w) => name.includes(w))) continue;
  try {
    await test();
    console.log('ok  ', name);
  } catch (e) {
    failed++;
    console.log('FAIL', name, '\n    ', String(e.message).slice(0, 700));
  }
}
await browser.close();
server.close();
process.exit(failed ? 1 : 0);
