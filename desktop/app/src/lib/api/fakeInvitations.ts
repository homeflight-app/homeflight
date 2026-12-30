// The fake engine's open invitations.
import type { Invitation } from './types';

const DAY_S = 24 * 60 * 60;
const open = new Map<string, Invitation>();
/** Those by a code: they are not listed, as the engine does not list them. */
const unlisted = new Set<string>();

export function invitePerson(id: string, nameHint: string, listed = true): void {
  if (!listed) unlisted.add(id);
  const expires = Math.floor(Date.now() / 1000) + DAY_S;
  open.set(id, { id, nameHint, link: 'https://homeflight.app/i#fake', expires });
}

export const fakeInvitations = {
  list: (): Invitation[] => [...open.values()].filter((i) => !unlisted.has(i.id)),
  name: (id: string): string | null => open.get(id)?.nameHint ?? null,
  /** Closes the invitation and gives its name; null when `id` is not one. */
  take(id: string): string | null {
    const name = open.get(id)?.nameHint ?? null;
    open.delete(id);
    return name;
  },
};
