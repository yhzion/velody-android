// Rehearses the stage of a group before anybody may approve it: the real page plays the package on the graphics card, on four screens, and every frame of the
// song is measured as it was drawn. Without sound, without the network, and without a verdict: that is the review's.
//   node tools/stage/rehearse.mjs <folder> [--package FILE] [--reference FILE] [--sample]
// The folder has stage.jsonl, the messages of the song's stage as they were recorded, and package.json and reference.json, unless other files are named:
// --package prepared/<key>/package-<digest>.json. All of them lie in the folder itself; a link is not followed. Written is <folder>/rendered.json, whole or not at all.
// --sample measures the first seconds only and writes rendered.sample.json, which names no recording, no edition and no package, so that no review takes it. A
// reference that says "sample": true is good for nothing else.
// Ends with 0, with 2 when somebody on the stage was in none of the pictures (`gaps`: null in the file, and the review calls it incomplete), or with 1 when
// nothing was written: a frame was not drawn, the card is taken, or a file does not fit.
import { execFileSync } from 'child_process';
import { randomBytes } from 'crypto';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
import { parseArgs } from 'util';
import { open } from './page.mjs';
import { clock, FPS, Rehearsal, staged, watch, WATCHED } from './rehearsal.mjs';
import { room } from './room.mjs';

const SAMPLE = 90; // frames
const CHUNK = 60; // frames that are asked for at once
const MOST = 10 * 60 * FPS; // frames of a song
const LIMIT = 60; // min for all of it
const DPR = 2.25; // of the phone
const OFFLINE = ['--proxy-server=http://127.0.0.1:9', '--force-webrtc-ip-handling-policy=disable_non_proxied_udp']; // nobody answers there; only this machine is asked directly
const STAGE = path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage');
const FACTS = `import json, sys
import dance_review, editions
print(json.dumps({"package": editions.digest(json.loads(sys.stdin.buffer.read())), "renderer": editions.renderer(), "views": dance_review.VIEWS}))`;

const must = (ok, what) => {
  if (!ok) throw new Error(what);
};
/** Of the text of a package, not of its file: what is measured is what was digested. */
const facts = (text) => JSON.parse(execFileSync('python3', ['-c', FACTS], { cwd: STAGE, encoding: 'utf8', input: text }));

/** The text of a regular file of the folder, which is a real path. Where the opened file really lies is asked of the open file, so that no link on the way there leads elsewhere. */
function supplied(folder, name) {
  const file = path.resolve(folder, name), way = path.relative(folder, file);
  must(way && way.split(path.sep)[0] !== '..', `${name} is not in the folder`);
  const from = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK); // a pipe is not waited for
  try {
    must(fs.fstatSync(from).isFile(), `${name} is no file`);
    must(fs.readlinkSync(`/proc/self/fd/${from}`) === file, `${name} leads elsewhere`);
    return fs.readFileSync(from, 'utf8');
  } finally {
    fs.closeSync(from);
  }
}

/** Whole or not at all, and for nobody else's eyes. In pieces, for all of it is more than one text may hold. */
function write(file, value) {
  must(fs.lstatSync(file, { throwIfNoEntry: false })?.isFile() ?? true, `${file} is no file`);
  const part = `${file}.${randomBytes(6).toString('hex')}.part`;
  const out = fs.openSync(part, 'wx', 0o600);
  const put = (v, deep) => {
    if (!deep || !v || typeof v !== 'object' || Array.isArray(v)) return void fs.writeSync(out, JSON.stringify(v));
    Object.entries(v).forEach(([k, w], n) => {
      fs.writeSync(out, `${n ? ',' : '{'}${JSON.stringify(k)}:`);
      put(w, deep - 1);
    });
    fs.writeSync(out, Object.keys(v).length ? '}' : '{}');
  };
  try {
    put(value, 4);
    fs.fsyncSync(out);
    fs.renameSync(part, file);
  } catch (e) {
    fs.rmSync(part, { force: true });
    throw e;
  } finally {
    fs.closeSync(out);
  }
}

/** Plays the first `n` frames on one screen into the rehearsal. Returns the name of the graphics card. */
async function play(view, rows, pack, n, rehearsal) {
  must(room(), 'the graphics card has no room now, and nothing else is measured on');
  const [w, h] = view.split('x').map(Number);
  const { page, feed, said, close } = await open({ w, h, dpr: DPR, args: OFFLINE, init: clock });
  try {
    const card = await page.evaluate(() => {
      const gl = __stage.take?.space.gl;
      return gl ? String(gl.getParameter(gl.getExtension('WEBGL_debug_renderer_info')?.UNMASKED_RENDERER_WEBGL ?? gl.RENDERER)) : 'nothing';
    });
    must(/nvidia/i.test(card), `${view}: drawn by ${card}`);
    const strange = [];
    page.on('request', (q) => /^(https?|wss?):/.test(q.url()) && new URL(q.url()).hostname !== '127.0.0.1' && strange.push(q.url()));
    await page.evaluate(() => void (__stage.take.witness = true)); // before the first scene is ordered
    await feed(rows, { id: pack.recording });
    must(await page.evaluate(() => !!__stage.take.score), `${view}: the page does not take this package. ${said.filter((s) => s.startsWith('ensemble')).join(' ')}`);
    const stands = () => page.waitForFunction(() => {
      const r = __stage.take.rehearsal();
      return r.why === null && !!r.cast; // whether anybody is in the picture is measured, not waited for
    }, null, { timeout: 120000, polling: 100 });
    await stands().catch(async () => must(false, `${view}: the group never came on: ${await page.evaluate(() => __stage.take.rehearsal().why ?? 'nobody is in the picture')}`));
    await page.evaluate(watch, WATCHED);
    await page.evaluate(() => __rehearsal.begin());
    for (let from = 0; from < n; from += CHUNK) {
      const { out, missing } = await page.evaluate(([a, b]) => __rehearsal.run(a, b), [from, Math.min(n, from + CHUNK)]);
      must(!missing, `${view}, frame ${missing?.frame} (${(missing?.frame / FPS).toFixed(2)} s): ${missing?.why}`);
      out.forEach((shown, k) => rehearsal.add(view, from + k, shown));
    }
    must(!strange.length, `${view}: the page asked for ${strange[0]}`);
    const errors = said.filter((s) => s.startsWith('PAGE ERROR'));
    must(!errors.length, `${view}: ${errors[0]}`);
    return card;
  } finally {
    await close();
  }
}

async function main() {
  const { values, positionals } = parseArgs({ allowPositionals: true, options: { package: { type: 'string', default: 'package.json' }, reference: { type: 'string', default: 'reference.json' }, sample: { type: 'boolean', default: false } } });
  must(positionals.length === 1, 'usage: rehearse.mjs <folder> [--package FILE] [--reference FILE] [--sample]');
  must(fs.lstatSync(path.resolve(positionals[0]), { throwIfNoEntry: false })?.isDirectory(), `${positionals[0]} is no folder`);
  const folder = fs.realpathSync(positionals[0]), text = supplied(folder, values.package);
  const before = facts(text);
  const pack = JSON.parse(text), reference = JSON.parse(supplied(folder, values.reference));
  must(values.sample || !reference.sample, 'the reference is only a sample: nothing but --sample takes it');
  must(pack.fps === FPS && Number.isInteger(pack.frames) && pack.frames > 0 && pack.frames <= MOST, `the package has ${pack.frames} frames, at most ${MOST} are measured`);
  must(['recording', 'edition', 'frames'].every((k) => reference[k] === pack[k]) && JSON.stringify([...reference.members].sort()) === JSON.stringify(pack.members.map((m) => m.id).sort()),
    'the reference and the package are not of the same performance');
  const rows = staged(supplied(folder, 'stage.jsonl').split('\n').filter((l) => l.trim()).map((l) => JSON.parse(l)), pack);

  const n = values.sample ? Math.min(SAMPLE, pack.frames) : pack.frames;
  const rehearsal = new Rehearsal(pack, n, new Set(reference.sections.flatMap((s) => Object.keys(s.protect))));
  const began = Date.now();
  const alarm = setTimeout(() => {
    console.error(`stopped after ${LIMIT} minutes, nothing was written`);
    process.exit(1);
  }, LIMIT * 60000);
  let card;
  try {
    for (const view of before.views) {
      card = await play(view, rows, pack, n, rehearsal);
      console.error(`${view}: ${n} frames, ${Math.round((Date.now() - began) / 1000)} s so far`);
    }
  } finally {
    clearTimeout(alarm);
  }
  const after = facts(supplied(folder, values.package));
  must(after.package === before.package && after.renderer === before.renderer, 'the package or the renderer was changed during the rehearsal');

  const rendered = { ...rehearsal.finish(before.views, reference.sections), package: before.package, renderer: before.renderer, card };
  if (values.sample) Object.assign(rendered, { sample: true, recording: null, edition: null, package: null, renderer: null });
  const out = path.join(folder, values.sample ? 'rendered.sample.json' : 'rendered.json');
  write(out, rendered);
  console.log(JSON.stringify({ written: out, sample: values.sample, frames: n, views: before.views, card, package: rendered.package, renderer: rendered.renderer, gaps: rendered.gaps }));
  return rendered.gaps.length ? 2 : 0;
}

process.exitCode = await main().catch((e) => {
  console.error(`nothing was written: ${e.message}`);
  return 1;
});
