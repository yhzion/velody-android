// The live services come first: the ear, the painter and the voices share the graphics card with these tools.
import { execFileSync } from 'child_process';

const KEEP = 6 * 1024; // MiB that stay free once a browser has loaded
const TAKES = 1024; // what a browser with a heavy song takes at most
/** Whether a test browser may use the graphics card (number 0) now. */
export function room() {
  try {
    return Number(execFileSync('nvidia-smi', ['-i', '0', '--query-gpu=memory.free', '--format=csv,noheader,nounits'], { encoding: 'utf8' })) >= KEEP + TAKES;
  } catch {
    return false; // no card, or nobody can tell
  }
}
export const GPU = ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization', '--mute-audio'];
export const CPU = ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'];
