// How far every point of a letter is from its edge: with that the graphics card can draw it at any size, thicker or thinner, as a
// line, melting, or half way to another shape, and always with a clean edge.

export const N = 176; // points on a side
export const BAND = 0.2; // em; beyond it a point is only "far"
export const ROOM = 0.17; // em around the letter, for what grows out of it
export const LAYERS = 80; // letters on the graphics card at once

/** Fills a layer of RGBA half floats from {p: [{c: pieces}]}, a letter in thousandths of an em around its middle (cx, cy) with half size
 *  `half`: red, green and blue are its parts, alpha the whole. Self-contained, because it also runs as the text of a worker. */
export function field(shape, cx, cy, half, N, BAND) {
  const S = N * N;
  const out = new Float32Array(S * 4).fill(-BAND);
  const near = new Float32Array(S);
  const winds = new Int16Array(S);
  const px = (2 * half) / N / 1000; // em between two points
  const toX = (v) => (v - cx + half) / (2 * half) * N - 0.5;
  const toY = (v) => (v - cy + half) / (2 * half) * N - 0.5;
  const reach = BAND / px;
  shape.p.slice(0, 3).forEach((part, channel) => {
    for (const piece of part.c) {
      near.fill(reach * reach);
      winds.fill(0);
      for (const c of piece) {
        const n = c.length >> 1;
        for (let k = 0; k < n; k++) {
          const q = (k + 1) % n;
          const ax = toX(c[k * 2]), ay = toY(c[k * 2 + 1]), bx = toX(c[q * 2]), by = toY(c[q * 2 + 1]);
          const dx = bx - ax, dy = by - ay;
          const ll = dx * dx + dy * dy || 1e-9;
          const x0 = Math.max(0, Math.ceil(Math.min(ax, bx) - reach)), x1 = Math.min(N - 1, Math.floor(Math.max(ax, bx) + reach));
          const y0 = Math.max(0, Math.ceil(Math.min(ay, by) - reach)), y1 = Math.min(N - 1, Math.floor(Math.max(ay, by) + reach));
          for (let y = y0; y <= y1; y++) for (let x = x0, i = y * N + x0; x <= x1; x++, i++) {
            const t = Math.max(0, Math.min(1, ((x - ax) * dx + (y - ay) * dy) / ll));
            const ex = ax + dx * t - x, ey = ay + dy * t - y;
            const d = ex * ex + ey * ey;
            if (d < near[i]) near[i] = d;
          }
          if (dy === 0) continue;
          const up = dy > 0 ? 1 : -1; // which way round the edge goes, for every point to the right of it
          const r0 = Math.max(0, Math.ceil(Math.min(ay, by))), r1 = Math.min(N - 1, Math.ceil(Math.max(ay, by)) - 1);
          for (let y = r0; y <= r1; y++) {
            const from = Math.max(0, Math.ceil(ax + ((y - ay) / dy) * dx));
            if (from < N) winds[y * N + from] += up;
          }
        }
      }
      for (let y = 0; y < N; y++) {
        let w = 0;
        for (let x = 0, i = y * N; x < N; x++, i++) {
          w += winds[i];
          const d = Math.min(BAND, Math.sqrt(near[i]) * px) * (w ? 1 : -1);
          if (d > out[i * 4 + channel]) out[i * 4 + channel] = d;
          if (d > out[i * 4 + 3]) out[i * 4 + 3] = d;
        }
      }
    }
  });
  const f = new Float32Array(1), u = new Uint32Array(f.buffer), half16 = new Uint16Array(S * 4);
  for (let i = 0; i < S * 4; i++) {
    f[0] = out[i];
    const v = u[0], e = ((v >>> 23) & 255) - 112;
    half16[i] = ((v >>> 16) & 0x8000) | (e <= 0 ? 0 : (e << 10) | ((v >>> 13) & 0x3ff));
  }
  return half16;
}

/** Makes fields beside the page, so that no frame waits for them; on the page itself where there are no workers. */
export function makeFields(done) {
  const run = ({ id, shape, cx, cy, half }) => done(id, field(shape, cx, cy, half, N, BAND));
  let worker = null;
  try {
    const text = `const field = ${field}; onmessage = ({ data: d }) => { const f = field(d.shape, d.cx, d.cy, d.half, ${N}, ${BAND}); postMessage({ id: d.id, f }, [f.buffer]); };`;
    worker = new Worker(URL.createObjectURL(new Blob([text], { type: 'text/javascript' })));
    worker.onmessage = ({ data }) => done(data.id, data.f);
  } catch { /* below */ }
  return (job) => (worker ? worker.postMessage(job) : setTimeout(run, 0, job));
}
