import { cleanup, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import App from '../../App.svelte';
import { api } from '../../lib/api';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

// Alone in its file: the list of destinations is read once and kept.
it('with_only_an_invitation_the_app_starts_on_home', async () => {
  let arrive = (): void => {};
  const list = vi
    .spyOn(api, 'destinations')
    .mockReturnValue(new Promise((done) => (arrive = () => done([]))));
  vi.spyOn(api, 'invitations').mockResolvedValue([
    { id: 'i1', nameHint: 'Ana', link: 'https://homeflight.app/i#x', expires: 2e9 },
  ]);
  render(App);
  // While the list is on its way, neither Home without devices nor the welcome.
  await vi.waitFor(() => expect(list).toHaveBeenCalled());
  expect(screen.queryByRole('img', { name: 'Homeflight' })).toBeNull();
  expect(screen.queryByRole('heading')).toBeNull();
  arrive();
  const waiting = 'Waiting for the invitation for Ana to be opened';
  expect(await screen.findByRole('heading', { name: waiting })).toBeTruthy();
  expect(screen.queryByRole('heading', { name: 'Send photos and files' })).toBeNull();
});
