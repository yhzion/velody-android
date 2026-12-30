// One disclosure for the things on stage. The cue names a material; only the local catalog can credit it.
import { el } from './cards.js';

const credits = new Map();
let panel;

function disclosure() {
  const button = el('button', '', el('span', '', 'Credits'));
  const notes = el('section');
  const root = el('div', '', button, notes);
  root.id = 'solid-credits';
  root.lang = 'en';
  notes.id = 'solid-sources';
  notes.tabIndex = 0;
  notes.setAttribute('aria-label', '3D object credits');
  button.setAttribute('aria-controls', notes.id);
  const show = (open) => {
    notes.hidden = !open;
    button.setAttribute('aria-expanded', String(open));
    if (open) notes.scrollTop = 0;
  };
  show(false);
  button.addEventListener('click', () => show(notes.hidden));
  root.addEventListener('keydown', (e) => {
    if (e.key !== 'Escape' || notes.hidden) return;
    show(false);
    button.focus();
  });
  root.addEventListener('focusout', (e) => {
    if (!root.contains(e.relatedTarget)) show(false);
  });
  document.head.append(el('style', '', `
    #solid-credits { position: fixed; z-index: 20; right: 12px; top: calc(84px + var(--queue-extra, 0px)); }
    body.navigating #solid-credits { display: none; }
    body.asked-side #solid-credits { left: 12px; right: auto; }
    body.asked-side #solid-sources { left: 0; right: auto; max-width: calc(64vw - 24px); }
    #solid-credits button { padding: 0; height: 44px; background: none; border: 0; color: var(--k-ink); cursor: pointer; font: 600 13px/1 var(--ui); }
    #solid-credits span { display: block; border: 1px solid #ffffff45; border-radius: 16px; background: #11141dea; padding: 8px 13px; }
    #solid-credits button:hover span { border-color: var(--k-quiet); }
    #solid-credits button[aria-expanded=true] span { border-color: var(--k-mark); color: var(--k-mark); }
    #solid-credits :focus-visible { outline: 2px solid var(--k-mark); outline-offset: 2px; }
    #solid-sources { position: absolute; right: 0; box-sizing: border-box; width: min(440px, 100vw - 24px); max-height: min(42dvh, 100dvh - 240px - var(--queue-extra, 0px));
      overflow: auto; overscroll-behavior: contain; padding: 14px 16px; background: var(--k-ground); color: var(--k-ink); border: 1px solid var(--k-line); border-radius: 18px;
      font: 400 14px/1.45 var(--ui); white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; -webkit-user-select: text; }
    @media (max-width: 600px) { #solid-sources { max-height: min(20dvh, 100dvh - 240px - var(--queue-extra, 0px)); } }
    #solid-sources p { margin: 0; }
    #solid-sources p::first-line { font-weight: 600; color: var(--k-mark); }
    #solid-sources p + p { border-top: 1px solid var(--k-line); margin-top: 12px; padding-top: 12px; }
  `));
  document.body.append(root);
  return { root, notes, show };
}

const BACKOFF = [500, 1500]; // two more chances for the same figure, never a request per frame
async function request(key, entry, attempt = 0) {
  const url = `/simready/credit/${key.slice(0, -4)}.txt`;
  const { signal } = entry.controller;
  if (signal.aborted) return;
  const retry = () => {
    if (!signal.aborted && attempt < BACKOFF.length) entry.retry = setTimeout(request, BACKOFF[attempt], key, entry, attempt + 1);
  };
  let text;
  try {
    const response = await fetch(url, { mode: 'same-origin', redirect: 'error', cache: 'no-store', signal });
    if (response?.status >= 500) return retry();
    if (response?.status !== 200 || !/^text\/plain(?:;|$)/i.test(response.headers.get('content-type'))) return;
    text = await response.text();
  } catch { return retry(); } // network failure, including a broken response body
  if (signal.aborted || !text?.includes('SimReady Assets') || !text.includes('CC BY 4.0')) return;

  // Whichever arrives first, the picture or the first draw. If neither comes, there is nothing to credit.
  const reveal = () => {
    if (entry.note || signal.aborted) return;
    panel ??= disclosure();
    entry.note = el('p', '', text);
    panel.notes.append(entry.note);
    panel.root.hidden = false;
  };
  if (entry.figure === null) return reveal(); // a song has drawn this model directly into the scene
  const img = entry.figure.querySelector(':scope > img');
  if (img?.naturalWidth || entry.figure.classList.contains('solid')) return reveal();
  img?.addEventListener('load', reveal, { once: true, signal });
  entry.figure.addEventListener('solid', reveal, { once: true, signal });
}

/** Called with the stage's current figures, not the queue, outgoing cues or the renderer's fading solids. */
export function syncCredits(active) {
  if (!active?.size && !credits.size) return;
  for (const [key, entry] of credits) {
    if (active?.get(key) === entry.figure) continue;
    clearTimeout(entry.retry);
    entry.controller.abort();
    entry.note?.remove();
    credits.delete(key);
    if (panel && !panel.notes.childElementCount) {
      panel.show(false);
      panel.root.hidden = true;
    }
  }
  if (!active) return;
  for (const [key, figure] of active) {
    if (credits.has(key)) continue;
    const entry = { figure, controller: new AbortController() };
    credits.set(key, entry);
    request(key, entry);
  }
}
