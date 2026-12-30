// Sent or received at a glance, and clearing the history.
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from '../../lib/api';
import type { SendState, Transfer } from '../../lib/api/types';
import { time } from '../../lib/i18n/format';
import { stores } from '../../lib/stores.svelte';
import History from './History.svelte';

const NOW = Math.floor(Date.now() / 1000);
const AT = time(NOW);

function transfer(overrides: Partial<Transfer> = {}): Transfer {
  return {
    id: 'x',
    direction: 'sent',
    peer: 'p',
    peerName: 'Study',
    names: ['a.pdf'],
    bytes: 1,
    state: { kind: 'delivered', time: NOW },
    phrase: { key: 'state.waiting_on', params: [['name', 'Study']] },
    updated: NOW,
    folder: null,
    path: null,
    note: null,
    action: null,
    ...overrides,
  };
}

const show = (...transfers: Transfer[]) =>
  render(History, { transfers, now: NOW, keepHistory: true });
const row = () => screen.getByRole('button', { name: /Study/ });
const second = () => row().querySelector('.sub')!.textContent!.replace(/\s+/g, ' ').trim();
const received = { direction: 'received', folder: 'Photos' } as const;

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  stores.transfers = [];
});

describe('sent or received', () => {
  it('the_second_line_begins_with_the_word', () => {
    show(transfer());
    expect(second()).toBe(`Sent · Delivered · ${AT}`);
    cleanup();
    show(transfer(received));
    expect(second()).toBe(`Received · Photos · ${AT}`);
  });

  it('the_badge_points_up_for_sent_and_down_for_received', () => {
    show(transfer());
    expect(row().querySelector('.way.sent')).toBeTruthy();
    const up = row().querySelector('.way path')!.getAttribute('d');
    cleanup();
    show(transfer(received));
    expect(row().querySelector('.way.received')).toBeTruthy();
    expect(row().querySelector('.way path')!.getAttribute('d')).not.toBe(up);
  });

  it('a_reader_hears_the_word_once_and_never_the_arrow', () => {
    show(transfer(received));
    expect(row().getAttribute('aria-label')).toBe(
      `a.pdf from Study, Received, Photos, ${AT}, Open folder`,
    );
    expect(row().querySelector('.way')!.getAttribute('aria-hidden')).toBe('true');
  });

  it('the_group_of_a_row_with_its_own_button_does_not_say_it_again', () => {
    const note = { linkHost: 'example.org', text: null };
    show(transfer({ ...received, note, action: { kind: 'button', act: 'openLink' } }));
    expect(screen.getByRole('group').getAttribute('aria-label')).toBe('Link from Study');
    expect(row().getAttribute('aria-label')).toContain('Received');
  });

  it.each<[SendState, string]>([
    [{ kind: 'cancelled', time: NOW }, 'Cancelled'],
    [{ kind: 'failed', reason: 'other', time: NOW }, 'Not sent'],
    [{ kind: 'expired', time: NOW }, 'Not sent'],
    [{ kind: 'waiting', reason: { kind: 'deviceOn' } }, 'Waiting for Study to connect'],
  ])('what_was_not_sent_shows_only_its_state_with_the_arrow %o', (state, said) => {
    show(transfer({ state }));
    expect(second()).toBe(`${said} · ${AT}`);
    // Only there: no column at the right.
    expect(row().querySelectorAll('.time')).toHaveLength(1);
    expect(row().querySelector('.way.sent')).toBeTruthy();
  });

  it('a_refused_one_says_so_with_its_time_once', () => {
    show(transfer({ state: { kind: 'declined', time: NOW } }));
    expect(second()).toBe(`Declined at ${AT}`);
    expect(row().getAttribute('aria-label')).toBe(`a.pdf to Study, Declined at ${AT}`);
    expect(row().querySelector('.way.sent')).toBeTruthy();
  });

  it('the_sheet_shows_both_signs_too', async () => {
    vi.spyOn(api, 'openSent').mockRejectedValue({ code: 'gone' });
    show(transfer());
    await fireEvent.click(row());
    const sheet = await screen.findByRole('dialog');
    const when = sheet.querySelector('.when')!.textContent!.replace(/\s+/g, ' ').trim();
    expect(when).toBe(`Sent · Today, ${AT} · Delivered`);
    expect(sheet.querySelector('.way.sent')).toBeTruthy();
  });
});

describe('clearing the history', () => {
  const button = () => screen.queryByRole('button', { name: 'Clear history' });
  const going = transfer({ id: 'going', state: { kind: 'sending', percent: 4 } });
  const noSpace = { kind: 'failed', reason: 'noSpace', time: NOW } as const;
  const goesOn = transfer({ id: 'on', state: noSpace, canCancel: true });

  it('is_offered_only_with_something_ended', () => {
    show(going, goesOn);
    expect(button()).toBeNull();
    cleanup();
    show(going, transfer());
    expect(button()).toBeTruthy();
  });

  it('asks_first_with_the_focus_on_cancel_and_escape_cancels', async () => {
    const clear = vi.spyOn(api, 'clearHistory').mockResolvedValue();
    show(transfer());
    await fireEvent.click(button()!);
    const dialog = screen.getByRole('dialog', { name: 'Clear the history?' });
    expect(dialog.textContent).toContain('with the texts and links received.');
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Cancel' }));
    await fireEvent.keyDown(dialog, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(clear).not.toHaveBeenCalled();
  });

  it('clear_asks_the_engine_once_and_closes', async () => {
    const clear = vi.spyOn(api, 'clearHistory').mockResolvedValue();
    show(transfer());
    await fireEvent.click(button()!);
    await fireEvent.click(screen.getByRole('button', { name: 'Clear' }));
    await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(clear).toHaveBeenCalledOnce();
  });

  it('one_that_fails_says_so_and_takes_nothing_away', async () => {
    vi.spyOn(api, 'clearHistory').mockRejectedValue({ code: 'other' });
    stores.transfers = [transfer()];
    show(transfer());
    await fireEvent.click(button()!);
    await fireEvent.click(screen.getByRole('button', { name: 'Clear' }));
    await tick();
    expect((await screen.findByText(/did.*work/)).textContent).toBeTruthy();
    expect(stores.transfers).toHaveLength(1);
  });
});
