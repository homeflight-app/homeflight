import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { api } from '../../lib/api';
import type { Transfer } from '../../lib/api/types';
import History from './History.svelte';

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const NOW = 1_790_000_000;
const TEXT: Transfer = {
  id: 't1',
  direction: 'received',
  peer: 'phone',
  peerName: 'My phone',
  names: [],
  bytes: 4,
  state: { kind: 'delivered' },
  phrase: { key: 'state.delivered', params: [] },
  updated: NOW,
  folder: null,
  path: null,
  note: { linkHost: null, text: '1234' },
  action: { kind: 'button', act: 'copy' },
  canRetry: false,
} as unknown as Transfer;

it('copy_says_copied_for_two_seconds_or_that_it_failed', async () => {
  vi.useFakeTimers();
  const copy = vi.spyOn(api, 'copyText').mockResolvedValue();
  render(History, { transfers: [TEXT], now: NOW, keepHistory: true });
  await fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
  await vi.advanceTimersByTimeAsync(0);
  expect(screen.getByRole('button', { name: 'Copied' })).toBeTruthy();
  await vi.advanceTimersByTimeAsync(2000);
  expect(screen.queryByRole('button', { name: 'Copied' })).toBeNull();
  copy.mockRejectedValue({ code: 'io' });
  await fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
  await vi.advanceTimersByTimeAsync(0);
  expect(screen.queryByRole('button', { name: 'Copied' })).toBeNull();
});
