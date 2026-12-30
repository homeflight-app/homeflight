import { afterEach, expect, it, vi } from 'vitest';
import { api } from './api';
import type { Destination, Transfer } from './api/types';
import { stores } from './stores.svelte';
import { flush, forget, recover, send, sending } from './sending.svelte';

const ANA: Destination = {
  id: 'ana',
  kind: 'person',
  name: 'Ana',
  folder: null,
  platform: 6,
  lastUsed: 1,
};

afterEach(() => {
  forget();
  stores.transfers = [];
  localStorage.clear();
  vi.restoreAllMocks();
});

it('a_held_send_is_marked_until_the_engine_has_it', async () => {
  let taken: (id: string) => void = () => {};
  vi.spyOn(api, 'sendNote').mockImplementation(() => new Promise((done) => (taken = done)));
  await send(ANA, { note: { kind: 'text', text: 'hello' } });
  const leaving = flush();
  expect(localStorage.getItem('hf.holding')).toBe('Ana');
  // Home drawn again meanwhile does not call it lost.
  recover();
  expect(sending.lost).toBeNull();
  taken('t1');
  await leaving;
  expect(localStorage.getItem('hf.holding')).toBeNull();
});

it('a_send_cut_while_leaving_is_lost_only_if_the_engine_does_not_list_it', async () => {
  const sent = (id: string) => ({ id, direction: 'sent', peer: 'ana' }) as Transfer;
  stores.transfers = [sent('before')];
  vi.spyOn(api, 'sendNote').mockImplementation(() => new Promise(() => {}));
  await send(ANA, { note: { kind: 'text', text: 'hello' } });
  void flush();
  // The app ends there, and another one starts.
  vi.resetModules();
  const [next, listed] = [await import('./sending.svelte'), await import('./stores.svelte')];
  listed.stores.transfers = [sent('before')];
  next.recover();
  expect(next.sending.lost).toBe('Ana');
  listed.stores.transfers = [sent('new'), sent('before')];
  next.recover();
  expect(next.sending.lost).toBeNull();
  expect(localStorage.getItem('hf.holding')).toBeNull();
});
