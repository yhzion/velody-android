// Loads the page's own modules into node, and writes moves in their notation (web/moves.js) as tables.
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';

const WEB = path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web');
/** A module of the page; node cannot know by its name that it is one. */
export const load = (name) => import(`data:text/javascript;base64,${Buffer.from(source(name)).toString('base64')}`);
const source = (name) => fs.readFileSync(path.join(WEB, name), 'utf8')
  .replace(/from '\.\/([\w.]+)'/g, (_, dep) => `from 'data:text/javascript;base64,${Buffer.from(source(dep)).toString('base64')}'`);
export const FOLDER = path.join(WEB, 'dance');
const { table } = await load('moves.js');

/** Writes a style as a table. */
export function write(style, moves, folder = FOLDER) {
  fs.mkdirSync(folder, { recursive: true });
  const all = Object.fromEntries(Object.entries(moves).map(([name, m]) => {
    const { keys, base, ease, bounce, sway, nod, flip, ...told } = m;
    return [name, { ...told, source: 'written', data: Buffer.from(table(m).buffer).toString('base64') }];
  }));
  const text = JSON.stringify({ style, moves: all });
  fs.writeFileSync(path.join(folder, `${style}.json`), `${text}\n`);
  return text.length;
}
