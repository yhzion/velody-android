// How far every point of a letter is from its edge: with that the graphics card can draw it at any size, thicker or thinner, as a
// line, melting, or half way to another shape, and always with a clean edge.
import { core, module } from './core.js';

export const N = 176; // points on a side, as in ../core/src/field.rs
export const ROOM = 0.17; // em around the letter, for what grows out of it
export const LAYERS = 80; // letters on the graphics card at once

/** The layer of RGBA half floats of {p: [{c: pieces}]}, a letter in thousandths of an em around its middle (cx, cy) with half size
 *  `half`: red, green and blue are its parts, alpha the whole. `core` is an instance of core.wasm.
 *  Self-contained, because it also runs as the text of a worker. */
export function field(core, { shape, cx, cy, half }, N) {
  core.letter(cx, cy, half);
  shape.p.slice(0, 3).forEach((part, channel) => {
    for (const piece of part.c) {
      for (const c of piece) for (let k = 0, n = c.length; k < n; k += 2) core.edge(c[k], c[k + 1], c[(k + 2) % n], c[(k + 3) % n]);
      core.piece(channel);
    }
  });
  return new Uint16Array(core.memory.buffer, core.layer(), N * N * 4).slice();
}

/** Makes fields beside the page, so that no frame waits for them; on the page itself where there are no workers. */
export function makeFields(done) {
  const run = (job) => done(job.id, field(core(), job, N));
  try {
    const text = `const field = ${field}; let core = null;
      onmessage = ({ data: d }) => { if (!core) return void (core = new WebAssembly.Instance(d, {}).exports); const f = field(core, d, ${N}); postMessage({ id: d.id, f }, [f.buffer]); };`;
    const worker = new Worker(URL.createObjectURL(new Blob([text], { type: 'text/javascript' })));
    worker.onmessage = ({ data }) => done(data.id, data.f);
    worker.postMessage(module);
    return (job) => worker.postMessage(job);
  } catch {
    return (job) => setTimeout(run, 0, job);
  }
}
