// Who hears the events of each pairing, so that no question is asked twice or lost.

/** Pairings a page holds: the page hears them, not App. */
export const held = new Set<string>();
/** Given up, or left after "Yes": a `paired` that comes late is still shown. */
export const left = new Set<string>();

export function giveUp(cancel: (id: string) => unknown, id: string): void {
  held.delete(id);
  left.add(id);
  void cancel(id);
}
