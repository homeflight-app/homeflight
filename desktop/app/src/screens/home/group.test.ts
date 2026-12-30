import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from '../../lib/api';
import type { Destination, Invitation, SendState, Transfer } from '../../lib/api/types';
import { firstSends } from '../../lib/firstSend.svelte';
import { sending } from '../../lib/sending.svelte';
import { stores } from '../../lib/stores.svelte';
import FirstSend from '../FirstSend.svelte';
import Home from '../Home.svelte';
import { dismissals } from './dismissed.svelte';
import { expired, forgetExpired } from './expired.svelte';

vi.mock('../../lib/drop', () => ({ onDrop: () => () => {} }));

const PHONE: Destination = {
  id: 'phone',
  kind: 'ownDevice',
  name: 'Phone',
  folder: null,
  platform: 6,
  lastUsed: 1,
};
const MARTA: Destination = { ...PHONE, id: 'marta', kind: 'person', name: 'Marta' };
const ANA: Invitation = {
  id: 'i1',
  nameHint: 'Ana',
  link: 'https://homeflight.app/i#x',
  expires: 4_000_000_000,
};

function send(id: string, state: SendState, peer = PHONE): Transfer {
  return {
    id,
    direction: 'sent',
    peer: peer.id,
    peerName: peer.name,
    names: ['a.jpg'],
    bytes: 1,
    state,
    phrase: { key: 'state.waiting_on', params: [['name', peer.name]] },
    updated: 1,
    folder: null,
    path: null,
    note: null,
    action: null,
  };
}

const ask = (id: string): Transfer => ({
  ...send(id, { kind: 'waiting', reason: { kind: 'accept' } }, MARTA),
  direction: 'received',
});

beforeEach(() => {
  vi.spyOn(api, 'destinations').mockResolvedValue([PHONE, MARTA]);
  vi.spyOn(api, 'transfers').mockResolvedValue([]);
  vi.spyOn(api, 'invitations').mockImplementation(async () => stores.invitations);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  localStorage.clear();
  Object.assign(firstSends, { answered: [], later: [], rows: false });
  Object.assign(stores, { transfers: [], invitations: [] });
  for (const old of [...expired.list]) forgetExpired(old.id);
});

async function home(transfers: Transfer[], invitations: Invitation[] = [], props = {}) {
  render(Home, props);
  await tick();
  Object.assign(stores, { destinations: [PHONE, MARTA], transfers, invitations });
  await tick();
}

const row = (name: RegExp) => screen.getByRole('button', { name });
const sheet = () => within(screen.getByRole('dialog'));
const title = () => screen.getByRole('heading', { level: 1 }).textContent;

describe('one pending thing', () => {
  it('an_invitation_has_no_chip_and_offers_send_again_and_cancel', async () => {
    const cancel = vi.spyOn(api, 'pairCancel').mockResolvedValue(undefined);
    await home([], [ANA]);
    expect(title()).toBe('Waiting for the invitation for Ana to be opened');
    expect(screen.queryByText('Waiting', { exact: true })).toBeNull();
    await fireEvent.click(screen.getByRole('button', { name: 'Send again' }));
    // The page that copies the link, the same as in Add.
    expect(screen.getByText(new RegExp(ANA.link.replace(/[.#]/g, '\\$&')))).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Copy link' })).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Back' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Cancel the invitation' }));
    expect(cancel).toHaveBeenCalledWith('i1');
  });

  it('a_failure_says_its_reason_and_its_buttons_no_more', async () => {
    await home([send('1', { kind: 'failed', reason: 'noSpace', time: 1 }, MARTA)]);
    expect(title()).toBe('Marta has no space left');
    const text = document.querySelector('main')!.textContent!;
    expect(text).not.toContain('Ask');
    expect(text).not.toContain('Make room');
    expect(screen.getByRole('button', { name: 'Send again' })).toBeTruthy();
  });

  it('one_without_space_that_goes_on_says_so_and_offers_cancel', async () => {
    const cancel = vi.spyOn(api, 'cancel').mockResolvedValue(undefined);
    const full: Transfer = {
      ...send('1', { kind: 'failed', reason: 'noSpace', time: 1 }),
      phrase: { key: 'state.waiting_space', params: [] },
      canCancel: true,
    };
    await home([full]);
    const main = document.querySelector('main')!;
    expect(main.textContent).toContain('it will go on');
    expect(screen.getByRole('button', { name: 'Send again' })).toBeTruthy();
    await fireEvent.click(within(main).getByRole('button', { name: 'Cancel' }));
    expect(cancel).toHaveBeenCalledWith('1');
    // The same in its sheet, when there are more.
    await home([full, send('2', { kind: 'waiting', reason: { kind: 'deviceOn' } })]);
    await fireEvent.click(screen.getAllByRole('button', { name: /Not sent/ })[0]!);
    expect(sheet().getByText(/it will go on/)).toBeTruthy();
    expect(sheet().getByRole('button', { name: 'Send again' })).toBeTruthy();
    await fireEvent.click(sheet().getByRole('button', { name: 'Cancel sending' }));
    expect(cancel).toHaveBeenCalledTimes(2);
  });

  it('waiting_says_no_nothing_to_do', async () => {
    await home([send('1', { kind: 'waiting', reason: { kind: 'deviceOn' } })]);
    expect(document.querySelector('main')!.textContent).not.toContain('nothing to do');
  });
});

describe('two or more pending things', () => {
  const going = send('1', { kind: 'sending', percent: 45 });
  const off = send('2', { kind: 'waiting', reason: { kind: 'deviceOn' } });
  const bad = send('3', { kind: 'failed', reason: 'other', time: 1 }, MARTA);

  it('the_title_counts_and_each_row_says_its_state_in_order', async () => {
    await home([going, off, bad], [ANA]);
    expect(title()).toBe('4 things pending');
    const rows = [...document.querySelectorAll('.group button')].map((b) =>
      b.getAttribute('aria-label'),
    );
    expect(rows).toEqual([
      expect.stringContaining('Not sent'),
      expect.stringMatching(/Sending, 45/),
      expect.stringContaining('Not connected'),
      expect.stringContaining('Not opened yet'),
    ]);
    // Heard, not written.
    expect(document.querySelector('.group')!.textContent).not.toContain('%');
    expect(document.querySelector('.group')!.textContent).not.toContain('home.');
  });

  it('only_sends_on_their_way_are_said_as_that', async () => {
    await home([going, send('4', { kind: 'preparing' })]);
    expect(title()).toBe('2 sends on their way');
    stores.transfers = [going, off];
    await tick();
    expect(title()).toBe('2 things pending');
  });

  it('without_network_the_title_says_so_over_the_rows', async () => {
    vi.useFakeTimers();
    await home([going, off]);
    window.dispatchEvent(new Event('offline'));
    await vi.advanceTimersByTimeAsync(5100);
    expect(title()).toBe('No connection');
    expect(document.querySelectorAll('.group button')).toHaveLength(2);
    window.dispatchEvent(new Event('online'));
    await tick();
    expect(title()).toBe('2 things pending');
    vi.useRealTimers();
  });

  it('each_send_has_its_progress_and_is_cancelled_from_its_sheet', async () => {
    const cancel = vi.spyOn(api, 'cancel').mockResolvedValue(undefined);
    await home([going, send('4', { kind: 'preparing' })]);
    expect(document.querySelectorAll('.group .line')).toHaveLength(2);
    await fireEvent.click(row(/Preparing/));
    await fireEvent.click(sheet().getByRole('button', { name: 'Cancel sending' }));
    expect(cancel).toHaveBeenCalledExactlyOnceWith('4');
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('a_device_that_is_off_is_told_in_its_sheet', async () => {
    await home([going, off]);
    await fireEvent.click(row(/Not connected/));
    expect(sheet().getByRole('heading').textContent).toBe('Phone is not connected');
    expect(sheet().getByText('It will be sent when the device connects.')).toBeTruthy();
  });

  it('from_five_three_and_show_more', async () => {
    await home([1, 2, 3, 4, 5].map((n) => send(String(n), { kind: 'preparing' })));
    expect(document.querySelectorAll('.group button')).toHaveLength(3);
    await fireEvent.click(screen.getByRole('button', { name: 'Show 2 more' }));
    expect(document.querySelectorAll('.group button')).toHaveLength(5);
  });

  it('hiding_a_failed_one_takes_out_only_its_row', async () => {
    await home([bad, going, off]);
    await fireEvent.click(row(/Not sent/));
    await fireEvent.click(sheet().getByRole('button', { name: 'Dismiss' }));
    expect(title()).toBe('2 things pending');
  });

  it('an_expired_invitation_keeps_its_name_and_is_made_again', async () => {
    const oninvite = vi.fn();
    await home([going], [{ ...ANA, expires: 1 }], { oninvite });
    expect(title()).toBe('2 things pending');
    stores.invitations = [];
    await fireEvent.click(row(/Invitation for Ana, Expired/));
    expect(sheet().getByRole('heading').textContent).toContain('expired');
    await fireEvent.click(sheet().getByRole('button', { name: 'Invite again' }));
    expect(oninvite).toHaveBeenCalledWith('Ana');
  });

  it('two_first_sends_are_rows_and_one_alone_is_a_dialog', async () => {
    const accept = vi.spyOn(api, 'acceptFirst').mockResolvedValue(undefined);
    render(FirstSend);
    await home([ask('a'), ask('b')]);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(title()).toBe('2 things pending');
    await fireEvent.click(screen.getAllByRole('button', { name: /Waiting for your answer/ })[0]!);
    await fireEvent.click(sheet().getByRole('button', { name: 'Accept' }));
    expect(accept).toHaveBeenCalledWith('a', true);
    stores.transfers = [ask('c')];
    firstSends.answered = [];
    await tick();
    expect(screen.getByRole('dialog').getAttribute('aria-label')).toContain('Marta wants');
  });

  it('while_a_new_send_is_in_the_title_even_one_pending_thing_has_its_row', async () => {
    await home([off]);
    expect(document.querySelectorAll('.group button')).toHaveLength(0);
    sending.held = { to: MARTA, payload: { note: { kind: 'text', text: 'hi' } } };
    await tick();
    expect(title()).toBe('Sending to Marta');
    expect(document.querySelectorAll('.group button')).toHaveLength(1);
    sending.held = null;
  });

  it('every_expired_invitation_of_the_session_is_kept', async () => {
    await home([], [{ ...ANA, id: 'e1', expires: 1 }]);
    stores.invitations = [{ ...ANA, id: 'e2', nameHint: 'Pedro', expires: 1 }];
    await tick();
    stores.invitations = [];
    await tick();
    expect(title()).toBe('2 things pending');
    expect(row(/Invitation for Ana, Expired/)).toBeTruthy();
    expect(row(/Invitation for Pedro, Expired/)).toBeTruthy();
  });
});

describe('what was put away', () => {
  it('stays_away_after_a_restart_and_only_while_it_is_in_the_history', () => {
    const first = dismissals();
    first.add('1');
    first.add('old');
    const next = dismissals();
    expect(next.ids.has('1')).toBe(true);
    next.prune([{ id: '1' }]);
    expect([...dismissals().ids]).toEqual(['1']);
  });

  it.each(['{', '"x"', 'null', '{"a":1}'])('a_broken_storage_is_nothing: %s', async (value) => {
    localStorage.setItem('hf.dismissed', value);
    expect([...dismissals().ids]).toEqual([]);
    await home([]);
    expect(title()).toBe('All set.');
  });

  it('the_sheet_of_a_first_send_says_once_what_accepting_lets_in', async () => {
    await home([ask('1'), ask('2')]);
    const all = /everything else they have waiting comes in too/;
    // Not on the rows.
    expect(screen.queryByText(all)).toBeNull();
    await fireEvent.click(screen.getAllByRole('button', { name: /Waiting for your answer/ })[0]!);
    expect(sheet().getAllByText(all)).toHaveLength(1);
  });
});
