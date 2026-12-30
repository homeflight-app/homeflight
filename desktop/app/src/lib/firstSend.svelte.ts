// A person's first sends that wait for the answer. They are read from the list of transfers, so that
// they are still asked about after a restart.
import { api } from './api';
import type { Transfer } from './api/types';
import { stores } from './stores.svelte';

const KEY = 'hf.answered';

/** `answered` is kept: an accepted send stays "waiting" in the engine until its files start to arrive. */
export const firstSends = $state({
  answered: JSON.parse(localStorage.getItem(KEY) ?? '[]') as string[],
  /** Closed without an answer, until the app starts again or the user asks. */
  later: [] as string[],
  /** The one the user opened: it does not come by itself. */
  wanted: null as string | null,
  /** Home shows them as rows, with other pending things: no dialog then. */
  rows: false,
});

export function waits(x: Transfer): boolean {
  const state = x.state;
  return x.direction === 'received' && state?.kind === 'waiting' && state.reason.kind === 'accept';
}

const open = () => stores.transfers.filter((x) => waits(x) && !firstSends.answered.includes(x.id));

/** The one question to show: the oldest that is not put off. */
export function question(): Transfer | undefined {
  return open()
    .filter((x) => !firstSends.later.includes(x.id))
    .sort((a, b) => a.updated - b.updated)[0];
}

/** Closing is not an answer: nothing of what waits now is asked about again by itself. */
export function putOff(): void {
  firstSends.later = open().map((x) => x.id);
}

export function askAgain(id: string): void {
  firstSends.wanted = id;
  firstSends.later = firstSends.later.filter((other) => other !== id);
}

/** Asks again about all that was put off. */
export function askAll(): void {
  firstSends.later = [];
}

function settle(ids: string[]): void {
  // Only what still waits is worth keeping.
  const waiting = new Set(stores.transfers.filter(waits).map((x) => x.id));
  firstSends.answered = [...firstSends.answered.filter((id) => waiting.has(id)), ...ids];
  localStorage.setItem(KEY, JSON.stringify(firstSends.answered));
}

export async function answer(x: Transfer, accept: boolean): Promise<void> {
  try {
    await api.acceptFirst(x.id, accept);
  } catch (error) {
    // `usage`: nothing waits under it any more (answered before, withdrawn or expired).
    if ((error as { code?: unknown }).code !== 'usage') throw error;
  }
  // Accepting takes all that the same person has waiting.
  settle(
    accept
      ? open()
          .filter((o) => o.peer === x.peer)
          .map((o) => o.id)
      : [x.id],
  );
}
