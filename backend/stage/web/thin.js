// Makes a prop light enough for a phone: fewer triangles, and for every matter one tight buffer of corners with the numbers of its triangles. Beside the
// page, for a thing of two million triangles takes a while. In: {id, parts: [{corners, indices}], most}; a corner is place, normal and way over the
// face (8 floats). Out: {id, parts: [{corners, indices} or null, where nothing is left]}, in the same order.
import { MeshoptSimplifier as lean } from './vendor/meshopt_simplifier.js';

const CORNER = 8;
const ERROR = 0.01; // of the size of a piece: how far its surface may move
const FEW = 300; // triangles a piece keeps: below that a thing is no longer what it was

function thinned({ corners, indices }, want) {
  if (indices.length > want) {
    const kept = new Float32Array((corners.length / CORNER) * 5); // normal and way over the face, which have to stay true
    for (let i = 0; i < kept.length / 5; i++) kept.set(corners.subarray(i * CORNER + 3, i * CORNER + CORNER), i * 5);
    const less = (flags) => lean.simplifyWithAttributes(indices, corners, CORNER, kept, 5, [0.5, 0.5, 0.5, 0.5, 0.5], null, want, ERROR, flags)[0];
    // Seams may be joined over, for without that hardly anything can be taken away; what is kept of them holds the edges and pictures that one sees.
    let out = less(['Permissive']);
    // Only what is still far too much loses its crumbs: a thin leg or the side of a cupboard would be one of them.
    if (out.length > want * 4) out = less(['Permissive', 'Prune']);
    indices = out;
  }
  if (!indices.length) return null;
  const [at, n] = lean.compactMesh(indices); // writes the new numbers into `indices`
  const out = new Float32Array(n * CORNER);
  for (let i = 0; i < at.length; i++) if (at[i] !== 0xffffffff) out.set(corners.subarray(i * CORNER, (i + 1) * CORNER), at[i] * CORNER);
  return { corners: out, indices: n > 65536 ? indices.slice() : Uint16Array.from(indices) };
}

onmessage = async ({ data: { id, parts, most } }) => {
  try {
    await lean.ready;
    const all = parts.reduce((n, p) => n + p.indices.length, 0);
    const share = Math.min(1, (most * 3) / all);
    const out = parts.map((p) => thinned(p, 3 * Math.max(FEW, Math.floor((p.indices.length / 3) * share))));
    postMessage({ id, parts: out }, out.flatMap((p) => (p ? [p.corners.buffer, p.indices.buffer] : [])));
  } catch (e) {
    postMessage({ id, why: String(e.message || e) });
  }
};
