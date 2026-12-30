// Starts that fail, Escape, and an invitation that ran out.
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import App from './App.svelte';
import { api } from './lib/api';
import { fake } from './lib/api/fake';
import type { AppEvent } from './lib/api/types';
import { sending, undoHold } from './lib/sending.svelte';

const FILE = '/home/me/Pictures/beach.jpg';
const click = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }));

afterEach(() => {
  cleanup();
  undoHold();
  vi.restoreAllMocks();
  Object.assign(sending, { choose: null, message: null });
  localStorage.clear();
});

// First: the store has not been loaded yet.
it('a_start_that_fails_offers_to_try_again_and_the_store_is_read_again', async () => {
  const destinations = vi.spyOn(api, 'destinations').mockRejectedValueOnce({ code: 'closed' });
  render(App);
  expect(await screen.findByRole('heading', { name: 'It did not work' })).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Settings' })).toBeNull();
  await click('Try again');
  expect(await screen.findByRole('button', { name: 'Send to My phone' })).toBeTruthy();
  expect(destinations.mock.calls.length).toBeGreaterThan(1);
});

it('files_sent_without_a_keyring_leave_its_screen', async () => {
  vi.spyOn(api, 'device').mockRejectedValue({ code: 'noKeyring' });
  const taken = vi.spyOn(api, 'takePendingFiles');
  render(App);
  expect(await screen.findByText(/gnome-keyring/)).toBeTruthy();
  fake.sendToApp([FILE]);
  await vi.waitFor(() => expect(taken).toHaveBeenCalled());
  await new Promise((done) => setTimeout(done, 20));
  expect(screen.getByText(/gnome-keyring/)).toBeTruthy();
});

it('escape_in_settings_or_adding_does_nothing_to_home_behind', async () => {
  render(App);
  await screen.findByRole('button', { name: 'Send to My phone' });
  // Escape closes the page over Home; what waits under it stays.
  for (const open of ['Settings', 'Add']) {
    sending.choose = { note: { kind: 'text', text: 'hello' } };
    await click(open);
    await fireEvent.keyDown(window, { key: 'Escape' });
    expect(sending.choose).not.toBeNull();
  }
});

it('escape_in_settings_does_not_undo_what_home_holds', async () => {
  render(App);
  await screen.findByRole('button', { name: 'Send to My phone' });
  sending.held = {
    to: { id: 'ana', kind: 'person', name: 'Ana', folder: null, platform: 6, lastUsed: 1 },
    payload: { note: { kind: 'text', text: 'hello' } },
  };
  await click('Settings');
  await fireEvent.keyDown(window, { key: 'Escape' });
  expect(sending.held).not.toBeNull();
  sending.held = null;
});

it('an_invitation_link_that_ran_out_is_said_as_a_link', async () => {
  const listeners: ((event: AppEvent) => void)[] = [];
  vi.spyOn(api, 'onEvent').mockImplementation((handler) => {
    listeners.push(handler);
    return () => {};
  });
  const start = vi.spyOn(api, 'pairStart').mockResolvedValue('p1');
  vi.spyOn(api, 'invitations').mockResolvedValue([]);
  render(App);
  await screen.findByRole('button', { name: 'Add' });
  await click('Add');
  await click(/^Someone else’s/);
  const field = await screen.findByRole('textbox');
  await fireEvent.input(field, { target: { value: 'Ana' } });
  await fireEvent.submit(field.closest('form')!);
  await click(/Send a link/);
  await vi.waitFor(() => expect(start).toHaveBeenCalled());
  await new Promise((done) => setTimeout(done, 20));
  for (const hear of listeners) {
    hear({ kind: 'pairing', id: 'p1', step: { kind: 'failed', reason: 'expired' } });
  }
  expect(await screen.findByText('This invitation no longer works')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Try again' })).toBeNull();
});
