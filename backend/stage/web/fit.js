// What the row of pills may give when it is narrow, and which layouts are tried in which order. Nothing here touches the page: queue.js lays out, this says what to try.

export const GIVES = [[], ['q-squeeze'], ['q-squeeze', 'q-tight'], ['q-squeeze', 'q-tight', 'q-brief'], ['q-squeeze', 'q-tight', 'q-plain']]; // what the pills may give, the least wanted first, as in cards.css

const down = (from, to) => (from < to ? [] : Array.from({ length: from - to + 1 }, (_, at) => from - at));

/** The layouts to try for ``all`` pills of ``kinds`` kinds, the most wanted first. Each is [how many pills, what they give (a place in ``GIVES``), whether every
 *  label must be whole]. As many as fit in the open come first; then one of each kind, giving the least that is wanted first; only then does a kind go. */
export function plans(all, kinds) {
  const last = GIVES.length - 1;
  return [...down(all, kinds).map((n) => [n, 0, true]), ...Array.from({ length: last }, (_, give) => [kinds, give + 1, true]), ...down(kinds - 1, 1).map((n) => [n, last, true]), [1, last, false]];
}
