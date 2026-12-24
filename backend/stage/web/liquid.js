// Any drawing becomes a pair of fields on a small grid: the distance to its edge, and the height of liquid that would fill it (a membrane under
// pressure, so that no form has creases). That is how Velody takes the shape of what she wears. The fields are worked out by core.wasm
// (source: ../core/src/form.rs); here are the numbers of each form, two for every cell.
import { core } from './core.js';

export const GRID = 96;
export const REACH = 150; // the grid spans -REACH..REACH
export const CELL = (REACH * 2) / GRID;

let desk = null; // where numbers lie in the memory of core.wasm while they are worked on
const work = () => {
  if (desk) return desk;
  const { memory, cover, form, outline, speed } = core();
  const at = (where, n) => new Float32Array(memory.buffer, where(), GRID * GRID * n);
  return (desk = { cover: at(cover, 1), f: at(form, 2), outline: at(outline, 2), speed: at(speed, 2) });
};

/** Fields of a coverage map (0..1 per cell); the liquid height settles over the next frames by relax(). */
export function formOf(cover) {
  const { cover: at, f } = work();
  at.set(cover);
  const deepest = core().take_form();
  return { f: f.slice(), source: (4 * CELL * CELL) / (deepest * deepest), sweeps: 90 };
}

/** A few sweeps of the membrane equation. */
export function relax(form, sweeps) {
  const n = Math.min(sweeps, form.sweeps);
  if (n <= 0) return;
  const { f } = work();
  f.set(form.f);
  form.source /= core().relax(n, form.source);
  form.sweeps -= n;
  form.f.set(f);
}

/** Her outline and its speed, drawn towards the fields `to` for `h` seconds: `pull` is what a unit of distance adds to the speed, `keep` what is left
 *  of it. Returns how far she still is from rest. */
export function flow(outline, speed, to, pull, keep, h) {
  const at = work();
  at.outline.set(outline);
  at.speed.set(speed);
  at.f.set(to);
  const still = core().flow(pull, keep, h);
  outline.set(at.outline);
  speed.set(at.speed);
  return still;
}
