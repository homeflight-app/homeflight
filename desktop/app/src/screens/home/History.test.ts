import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { api } from '../../lib/api';
import { sending } from '../../lib/sending.svelte';
import type { Transfer } from '../../lib/api/types';
import { setLanguage } from '../../lib/i18n';
import History from './History.svelte';

beforeAll(() => setLanguage('en'));
afterAll(() => setLanguage('system'));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const NOW = Math.floor(Date.now() / 1000);

function show(overrides: Partial<Transfer> = {}): void {
  const x: Transfer = {
    id: 'x',
    direction: 'sent',
    peer: 'p',
    peerName: 'Study',
    names: ['a.pdf'],
    bytes: 1,
    state: { kind: 'delivered', time: NOW },
    phrase: { key: 'state.delivered', params: [['time', String(NOW)]] },
    updated: NOW,
    folder: null,
    path: null,
    note: null,
    action: null,
    ...overrides,
  };
  render(History, { transfers: [x], now: NOW, keepHistory: true });
}

const row = () => screen.getByRole('button', { name: /Study/ });
const click = () => fireEvent.click(row());
const dialog = () => screen.findByRole('dialog');
const link = { linkHost: 'example.org', text: null };
const text = { linkHost: null, text: 'the whole text' };

describe('a click on a row', () => {
  it('received_file_opens_its_folder', async () => {
    const open = vi.spyOn(api, 'openFolder').mockResolvedValue();
    show({ direction: 'received' });
    await click();
    expect(open).toHaveBeenCalledWith('x');
  });

  it('a_received_folder_that_is_gone_is_said', async () => {
    vi.spyOn(api, 'openFolder').mockRejectedValue({ code: 'usage' });
    show({ direction: 'received' });
    await click();
    expect((await dialog()).textContent).toContain('File not found');
  });

  it('sent_file_opens_the_folder_with_it', async () => {
    const open = vi.spyOn(api, 'openSent').mockResolvedValue();
    show();
    await click();
    expect(open).toHaveBeenCalledWith('x');
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('a_sent_file_that_is_gone_is_said', async () => {
    vi.spyOn(api, 'openSent').mockRejectedValue({ code: 'gone' });
    show();
    await click();
    expect((await dialog()).textContent).toContain('File not found');
  });

  it('received_link_opens_from_the_row_and_the_button', async () => {
    const open = vi.spyOn(api, 'openLink').mockResolvedValue();
    const action = { kind: 'auto', act: 'openLink' } as const;
    show({ direction: 'received', names: [], note: link, action });
    await fireEvent.click(screen.getByRole('button', { name: 'Open' }));
    await fireEvent.click(screen.getByRole('button', { name: /Link from Study/ }));
    expect(open).toHaveBeenCalledTimes(2);
  });

  it('received_text_shows_it_whole_and_copies', async () => {
    const copy = vi.spyOn(api, 'copyText').mockResolvedValue();
    const action = { kind: 'button', act: 'copy' } as const;
    show({ direction: 'received', names: [], note: text, action });
    await fireEvent.click(screen.getByRole('button', { name: /Text from Study/ }));
    expect((await dialog()).textContent).toContain('the whole text');
    const [, inSheet] = screen.getAllByRole('button', { name: 'Copy' });
    await fireEvent.click(inSheet!);
    expect(copy).toHaveBeenCalledWith('x');
  });

  it('sent_link_shows_its_host', async () => {
    show({ names: [], note: link });
    await click();
    expect((await dialog()).textContent).toContain('example.org');
    expect(screen.queryByRole('button', { name: 'Copy' })).toBeNull();
  });

  it('sent_text_can_be_copied', async () => {
    show({ names: [], note: text });
    await click();
    expect(await screen.findByRole('button', { name: 'Copy' })).toBeTruthy();
  });

  it.each([
    [{ kind: 'failed', reason: 'noSpace', time: NOW }, 'No space on Study'],
    [{ kind: 'expired', time: NOW }, 'did not connect in time'],
    [{ kind: 'declined', time: NOW }, 'It was not accepted on Study'],
  ] as const)('a_send_that_ended_badly_says_why %o', async (state, said) => {
    show({ state });
    await click();
    expect((await dialog()).textContent).toContain(said);
  });

  it('send_again_when_it_can', async () => {
    const retry = vi.spyOn(api, 'retry').mockResolvedValue('y');
    show({ state: { kind: 'expired', time: NOW }, canRetry: true });
    await click();
    await fireEvent.click(await screen.findByRole('button', { name: 'Send again' }));
    expect(retry).toHaveBeenCalledWith('x');
    await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  });

  it('send_again_without_room_here_says_so_and_not_that_the_files_went', async () => {
    vi.spyOn(api, 'retry').mockRejectedValue({ code: 'noSpace' });
    show({ state: { kind: 'expired', time: NOW }, canRetry: true });
    await click();
    await fireEvent.click(await screen.findByRole('button', { name: 'Send again' }));
    await vi.waitFor(() => expect(sending.message).toContain('no space on this device'));
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('one_without_space_that_goes_on_says_so_and_can_be_cancelled', async () => {
    const cancel = vi.spyOn(api, 'cancel').mockResolvedValue();
    show({
      state: { kind: 'failed', reason: 'noSpace', time: NOW },
      phrase: { key: 'state.waiting_space', params: [] },
      canRetry: true,
      canCancel: true,
    });
    expect(row().textContent).toContain('it will go on');
    await click();
    expect((await dialog()).textContent).toContain('it will go on');
    expect(screen.getByRole('button', { name: 'Send again' })).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(cancel).toHaveBeenCalledWith('x');
    await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  });

  it('one_without_space_that_is_over_cannot_be_cancelled', async () => {
    show({ state: { kind: 'failed', reason: 'noSpace', time: NOW }, canRetry: true });
    await click();
    await dialog();
    expect(screen.queryByRole('button', { name: 'Cancel' })).toBeNull();
  });

  it('cancelled_shows_its_state_only', async () => {
    const state = { kind: 'cancelled', time: NOW } as const;
    show({ state, phrase: { key: 'state.cancelled', params: [['time', String(NOW)]] } });
    await click();
    expect((await dialog()).textContent).toContain('· Cancelled');
    expect(screen.queryByRole('button', { name: 'Send again' })).toBeNull();
    await fireEvent.click(screen.getByRole('button', { name: 'Close' }));
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('a_received_photo_shows_itself', async () => {
    const picture = vi.spyOn(api, 'picture').mockResolvedValue('data:image/png;base64,AA==');
    show({ id: 'photo', direction: 'received', names: ['a.jpg', 'b.pdf', 'c.PNG'] });
    await vi.waitFor(() => expect(document.querySelectorAll('img')).toHaveLength(2));
    expect(picture.mock.calls).toEqual([
      ['photo', 0],
      ['photo', 2],
    ]);
  });
});
