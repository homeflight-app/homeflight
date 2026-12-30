// An invitation that ran out leaves the engine's list: the app keeps each one while it runs.
import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import { api } from '../../lib/api';
import type { Invitation } from '../../lib/api/types';
import { stores } from '../../lib/stores.svelte';

const found = new SvelteMap<string, Invitation>();
/** Put away or made again: they do not come back. */
const gone = new SvelteSet<string>();
/** The open ones as last seen, to know which left because their time was up. */
let open: Invitation[] = [];

export const expired = {
  get list(): Invitation[] {
    return [...found.values()];
  },
};

function keep(invitation: Invitation): void {
  if (!gone.has(invitation.id)) found.set(invitation.id, invitation);
}

/** To be told each change of the engine's list, and the time now and then; `now` in seconds. */
export function expire(invitations: Invitation[], now: number): void {
  const ran = [...open, ...invitations].filter((old) => old.expires <= now);
  for (const invitation of ran) keep(invitation);
  open = [...invitations];
}

export function forgetExpired(id: string): void {
  gone.add(id);
  found.delete(id);
}

/** Nothing joined, invited nor said of an invitation; not told before the store is read. */
export const nothingYet = (): boolean =>
  stores.device !== null &&
  stores.destinations.length + stores.invitations.length + found.size === 0;

export function watchExpired(): () => void {
  return api.onEvent((event) => {
    if (event.kind !== 'pairing' || event.step.kind !== 'failed') return;
    if (event.step.reason !== 'expired') return;
    // The list is read again after this event: the name is still there.
    const invitation = stores.invitations.find((old) => old.id === event.id);
    if (invitation) keep(invitation);
  });
}
