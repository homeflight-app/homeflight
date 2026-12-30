import { afterEach, expect, it, vi } from 'vitest';
import { api } from './api';
import type { AppEvent } from './api/types';
import { load, retry, stores } from './stores.svelte';

afterEach(() => {
  delete api.newDevice;
  vi.restoreAllMocks();
});

it('a_device_that_joined_with_no_window_is_known_when_it_opens', async () => {
  let say: (event: AppEvent) => void = () => {};
  vi.spyOn(api, 'onEvent').mockImplementation((handler) => {
    say = handler;
    return () => {};
  });
  api.newDevice = async () => ({ name: 'Kitchen', at: 7 });
  await load();
  expect(stores.newDevice).toEqual({ name: 'Kitchen', at: 7 });
  say({ kind: 'newDevice', device: { name: 'Hall', at: 8 } });
  expect(stores.newDevice).toEqual({ name: 'Hall', at: 8 });
});

it('retry_pressed_twice_sends_once', async () => {
  let sent: (id: string) => void = () => {};
  const again = vi
    .spyOn(api, 'retry')
    .mockImplementation(() => new Promise((done) => (sent = done)));
  const both = [retry('t1'), retry('t1')];
  expect(again).toHaveBeenCalledOnce();
  sent('t2');
  await Promise.all(both);
  // A later failure can be sent again.
  void retry('t1');
  expect(again).toHaveBeenCalledTimes(2);
});
