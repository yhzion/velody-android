// How many uniforms the programs of a page have: the graphics of a workstation take them all, and a phone has room for few. WebGL2 promises 224 vectors in the
// shader of the pixels; with 261 she was not painted there at all.
import assert from 'assert/strict';

export const UNIFORMS = 224;

/** Runs in the page before anything else: keeps every program that is linked. */
export const init = () => {
  const link = WebGL2RenderingContext.prototype.linkProgram;
  window.__programs = [];
  WebGL2RenderingContext.prototype.linkProgram = function (p) {
    window.__programs.push([this, p]);
    return link.call(this, p);
  };
};

/** Fails when a program would not link on a phone. `least`: how many programs there must be, or nothing has been looked at. */
export async function fit(page, least) {
  const uniforms = await page.evaluate(() => window.__programs.filter(([gl, p]) => gl.isProgram(p)).map(([gl, p]) => {
    let n = 0;
    for (let i = 0; i < gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS); i++) {
      const u = gl.getActiveUniform(p, i);
      if (gl.getActiveUniforms(p, [i], gl.UNIFORM_BLOCK_INDEX)[0] < 0) n += ({ [gl.FLOAT_MAT4]: 4, [gl.FLOAT_MAT3]: 3, [gl.FLOAT_MAT2]: 2 }[u.type] ?? 1) * u.size; // what lies in a buffer has room of its own
    }
    return n;
  }));
  console.log(uniforms.length, 'programs, uniforms at most', Math.max(...uniforms));
  assert.ok(uniforms.length >= least, `only ${uniforms.length} programs were seen`);
  assert.ok(Math.max(...uniforms) <= UNIFORMS, `a program with ${Math.max(...uniforms)} uniforms does not link on a phone`);
}
