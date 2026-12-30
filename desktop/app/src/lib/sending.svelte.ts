// Choosing sends. The state lives outside the screens, so that
// leaving Home stops nothing.
import { getCurrentWindow } from '@tauri-apps/api/window';
import { api } from './api';
import type { Destination, NoteInput } from './api/types';
import { phrase, t } from './i18n';
import { stores } from './stores.svelte';

export type Payload = { files: string[]; bytes: number } | { note: NoteInput };

const HOLD_MS = 4000;
const SAY_MS = 6000;
/** Who a held send was for, kept while it is held: the app may die before it goes. */
const HELD_KEY = 'hf.holding';
/** Set once it goes to the engine: to whom, and the sends to them that were listed before. */
const LEAVING_KEY = 'hf.leaving';

export const sending = $state<{
  held: { to: Destination; payload: Payload } | null;
  /** What waits for the user to pick a place. */
  choose: Payload | null;
  /** A sentence shown for a few seconds under Home's. */
  message: string | null;
  /** The own send that can still be undone. */
  undoable: string | null;
  /** Who a send that never left was for. */
  lost: string | null;
  /** The row whose text was just copied: Home's region says it. */
  copied: string | null;
}>({ held: null, choose: null, message: null, undoable: null, lost: null, copied: null });

let holdTimer: ReturnType<typeof setTimeout> | undefined;
let sayTimer: ReturnType<typeof setTimeout> | undefined;
let unguard: Promise<() => void> | null = null;
let hidden = false;
let quitting = false;
/** Held sends on their way to the engine: still marked, and not lost. */
let leaving = 0;

export function say(message: string, ms = SAY_MS): void {
  clearTimeout(sayTimer);
  sending.message = message;
  sayTimer = setTimeout(() => (sending.message = null), ms);
}

/** The files at `paths`, or null after saying why they cannot be sent. */
export async function files(paths: string[]): Promise<Payload | null> {
  if (paths.length === 0) return null;
  const infos = await api.inspect(paths);
  if (infos.some((info) => info.isDir)) say(t('send.folders_refused'));
  else if (infos.some((info) => !info.readable)) say(t('send.unreadable'));
  else return { files: paths, bytes: infos.reduce((sum, info) => sum + info.bytes, 0) };
  return null;
}

function size(payload: Payload): number {
  if ('files' in payload) return payload.bytes;
  const { note } = payload;
  return new TextEncoder().encode(note.kind === 'link' ? note.url : note.text).length;
}

/** Sends at once to an own device or folder; holds a person's for four seconds. */
export async function send(to: Destination, payload: Payload): Promise<void> {
  // Only what was waiting stops waiting: something else dropped meanwhile leaves it there.
  if (sending.choose === payload) sending.choose = null;
  sending.message = null;
  if (to.kind === 'person') return hold(to, payload);
  const chosen = Date.now();
  const id = await deliver(to, payload);
  const left = HOLD_MS - (Date.now() - chosen);
  if (!id || left <= 0) return;
  sending.undoable = id;
  setTimeout(() => {
    if (sending.undoable === id) sending.undoable = null;
  }, left);
}

async function blockedSentence(to: Destination, payload: Payload): Promise<string | null> {
  const forecast = await api.forecast(to.id, size(payload));
  const why = forecast.blocked ? forecast.phrases[0] : undefined;
  // Today's limit stops nothing here: the engine takes the send and waits for the reset.
  return why && why.key !== 'plan.quota_today' ? phrase(why) : null;
}

const codeOf = (error: unknown) => (error as { code?: unknown } | null)?.code;

/** Whether this device had no room for the copy it sends. */
export const noRoom = (error: unknown) => codeOf(error) === 'noSpace';

/** Why a send to `name` did not begin. */
export function unsent(error: unknown, name: string): string {
  return noRoom(error) ? t('send.no_space') : t('fail.other', { name });
}

function fail(message: string): void {
  say(message);
  // A closed window cannot show it.
  if (hidden) void api.notifyFailure?.(message);
}

async function deliver(to: Destination, payload: Payload): Promise<string | null> {
  try {
    return 'files' in payload
      ? await api.sendFiles(to.id, payload.files)
      : await api.sendNote(to.id, payload.note);
  } catch (error) {
    const blocked =
      codeOf(error) === 'blocked' ? await blockedSentence(to, payload).catch(() => null) : null;
    fail(blocked ?? unsent(error, to.name));
    return null;
  }
}

/** While something is held, closing the window only hides it: the timer lives in the page. */
function guard(): void {
  if (!('__TAURI_INTERNALS__' in window) || unguard) return;
  const current = getCurrentWindow();
  unguard = current.onCloseRequested((event) => {
    event.preventDefault();
    hidden = true;
    void current.hide();
  });
}

/** Ends the hold and returns what was held. */
function take(): { to: Destination; payload: Payload } | null {
  clearTimeout(holdTimer);
  const held = sending.held;
  sending.held = null;
  void unguard?.then((stop) => stop());
  unguard = null;
  return held;
}

/** A window hidden only for a hold, with nothing left to do, goes as if it had been closed. */
async function done(): Promise<void> {
  if (!hidden || leaving || sending.held || quitting) return;
  hidden = false;
  const current = getCurrentWindow();
  // Opened again meanwhile: it stays. One that cannot be told stays hidden, as before.
  try {
    if (!(await current.isVisible())) await current.destroy();
  } catch (error) {
    console.error('the hidden window stays', error);
  }
}

/** Sends what is held, now: when its time is up, and before the app quits. */
export async function flush(): Promise<void> {
  const held = take();
  if (held) {
    leaving += 1;
    const { id } = held.to;
    localStorage.setItem(LEAVING_KEY, JSON.stringify({ to: id, before: sentTo(id) }));
    await deliver(held.to, held.payload);
    leaving -= 1;
    // Only now: the app may end before the engine has it.
    if (!leaving && !sending.held) localStorage.removeItem(HELD_KEY);
  }
}

/** Quits after what is held has left: the page's Quit, and one chosen in the tray or the menu. */
export async function quit(): Promise<void> {
  // The page is what asks to quit: its window stays until then.
  quitting = true;
  await flush()
    .finally(() => api.quit())
    .finally(() => (quitting = false));
}

function hold(to: Destination, payload: Payload): void {
  void flush();
  hidden = false;
  sending.held = { to, payload };
  localStorage.setItem(HELD_KEY, to.name);
  localStorage.removeItem(LEAVING_KEY);
  guard();
  holdTimer = setTimeout(() => void flush().then(done), HOLD_MS);
  const held = sending.held;
  // Only to learn that it is blocked: the card never waits for it.
  void blockedSentence(to, payload).then((sentence) => {
    if (sentence && sending.held === held) {
      take();
      localStorage.removeItem(HELD_KEY);
      fail(sentence);
      void done();
    }
  });
}

export function undoHold(): void {
  if (!take()) return;
  localStorage.removeItem(HELD_KEY);
  say(t('send.undone'), HOLD_MS);
}

export async function cancel(id: string): Promise<void> {
  const undo = sending.undoable === id;
  sending.undoable = null;
  try {
    await api.cancel(id);
  } catch {
    // It ended meanwhile: there is nothing to take back, and its state says so.
    return;
  }
  if (undo) say(t('send.undone'), HOLD_MS);
}

const sentTo = (to: string) =>
  stores.transfers.filter((x) => x.direction === 'sent' && x.peer === to).map((x) => x.id);

/** Whether the engine lists what was leaving: it goes on with it, or its row says that it failed. */
function taken(): boolean {
  const mark = localStorage.getItem(LEAVING_KEY);
  if (!mark) return false;
  const { to, before } = JSON.parse(mark) as { to: string; before: string[] };
  return sentTo(to).some((id) => !before.includes(id));
}

/** Finds a hold that the app's end cut short, once the sends are loaded. */
export function recover(): void {
  if (sending.held || leaving) return;
  if (taken()) forget();
  else sending.lost = localStorage.getItem(HELD_KEY);
}

export function forget(): void {
  sending.lost = null;
  localStorage.removeItem(HELD_KEY);
}
