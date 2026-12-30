// The failed sends the user has put away, kept for the next start.
import { SvelteSet } from 'svelte/reactivity';

const KEY = 'hf.dismissed';

/** What was kept; nothing, when it cannot be read: Home shows all the same. */
function kept(): string[] {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(KEY) ?? '[]');
    return Array.isArray(value) ? value.filter((id) => typeof id === 'string') : [];
  } catch {
    return [];
  }
}

export function dismissals() {
  const ids = new SvelteSet(kept());
  const save = () => localStorage.setItem(KEY, JSON.stringify([...ids]));
  return {
    ids,
    add(id: string): void {
      ids.add(id);
      save();
    },
    /** Keeps only those still in the history, so that the list does not grow for ever. */
    prune(history: { id: string }[]): void {
      const there = new SvelteSet(history.map((item) => item.id));
      for (const id of ids) if (!there.has(id)) ids.delete(id);
      save();
    },
  };
}
