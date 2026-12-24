// What core.wasm (source: ../core) works out for the page. It is fetched once: who needs a memory for himself makes an instance of his own, and a
// worker is handed the module.
export let module = null;
let coming = null;
const load = async (bytes) => (module = await WebAssembly.compile(bytes ?? (await (await fetch(new URL('core.wasm', import.meta.url))).arrayBuffer())));
/** Must have come before anything is worked out. Outside a browser the bytes are given. */
export const ready = (bytes) => (coming ??= load(bytes).catch((e) => {
  coming = null; // the next one to ask tries again
  throw e;
}));

export const instance = () => new WebAssembly.Instance(module, {}).exports;
let own = null;
/** The instance for all that leaves nothing behind in its memory. */
export const core = () => (own ??= instance());
