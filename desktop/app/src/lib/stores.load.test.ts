import { expect, it, vi } from 'vitest';
import { api } from './api';
import { fake } from './api/fake';
import type { AppEvent, Transfer } from './api/types';
import { load, stores } from './stores.svelte';

it('an_event_newer_than_what_was_read_at_the_start_is_kept', async () => {
  const [row] = await fake.transfers();
  const older: Transfer = { ...row!, id: 'a', state: { kind: 'preparing' } };
  const newer: Transfer = { ...older, state: { kind: 'delivered', time: 1 } };
  let say: (event: AppEvent) => void = () => {};
  vi.spyOn(api, 'onEvent').mockImplementation((handler) => {
    say = handler;
    return () => {};
  });
  // Read in Rust before the event, answered after it.
  vi.spyOn(api, 'transfers').mockImplementation(async () => {
    say({ kind: 'transfer', transfer: newer });
    say({ kind: 'transfer', transfer: { ...newer, id: 'b' } });
    return [older];
  });
  await load();
  expect(stores.transfers.map((t) => [t.id, t.state.kind])).toEqual([
    ['b', 'delivered'],
    ['a', 'delivered'],
  ]);

  // Cleared: `a` left the list, and one told while it was read stays.
  vi.spyOn(api, 'transfers').mockImplementation(async () => {
    say({ kind: 'transfer', transfer: { ...newer, id: 'c' } });
    return [{ ...newer, id: 'b' }];
  });
  say({ kind: 'history' });
  await vi.waitFor(() => expect(stores.transfers.map((t) => t.id)).toEqual(['c', 'b']));
});
