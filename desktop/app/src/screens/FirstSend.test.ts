import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from 'vitest';
import { api } from '../lib/api';
import type { Destination, Transfer } from '../lib/api/types';
import { firstSends } from '../lib/firstSend.svelte';
import { stores } from '../lib/stores.svelte';
import FirstSend from './FirstSend.svelte';
import Home from './Home.svelte';
import One from './settings/Destination.svelte';

vi.mock('../lib/drop', () => ({ onDrop: () => () => {} }));

const ANA: Destination = {
  id: 'ana',
  kind: 'person',
  name: 'Ana',
  folder: null,
  platform: 6,
  lastUsed: 1,
};

function waiting(id: string, updated: number, names = ['a.jpg', 'b.jpg']): Transfer {
  return {
    id,
    direction: 'received',
    peer: 'ana',
    peerName: 'Ana',
    names,
    bytes: 2_000_000,
    state: { kind: 'waiting', reason: { kind: 'accept' } },
    updated,
    note: null,
    folder: null,
  } as Transfer;
}

const QUESTION = 'Ana wants to send you 2 photos (2 MB)';
let acceptFirst: MockInstance<typeof api.acceptFirst>;

beforeEach(() => {
  acceptFirst = vi.spyOn(api, 'acceptFirst').mockResolvedValue(undefined);
  stores.destinations = [ANA];
  stores.transfers = [waiting('1', 1)];
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  localStorage.clear();
  Object.assign(firstSends, { answered: [], later: [] });
  stores.transfers = [];
});

describe('the first send of a person', () => {
  it('nothing_is_accepted_without_a_click', async () => {
    render(FirstSend);
    const dialog = screen.getByRole('dialog', { name: QUESTION });
    expect(document.activeElement).toBe(dialog);
    await fireEvent.keyDown(dialog, { key: 'Escape' });
    await tick();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(acceptFirst).not.toHaveBeenCalled();
  });

  it('says_what_accepting_lets_in_also_after_a_failure', async () => {
    acceptFirst.mockRejectedValue({ code: 'other' });
    render(FirstSend);
    const all = /If you accept, everything else they have waiting comes in too/;
    expect(screen.getByText(all)).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Accept' }));
    expect((await screen.findByText(/It did not work|Try again/)).textContent).toMatch(all);
  });

  it('no_thanks_declines', async () => {
    render(FirstSend);
    await fireEvent.click(screen.getByRole('button', { name: 'No, thanks' }));
    expect(acceptFirst).toHaveBeenCalledWith('1', false);
  });

  it('accept_takes_everything_of_that_person_with_one_answer', async () => {
    stores.transfers = [waiting('2', 2, ['notes.pdf']), waiting('1', 1)];
    render(FirstSend);
    expect(screen.getAllByRole('dialog')).toHaveLength(1);
    await fireEvent.click(screen.getByRole('button', { name: 'Accept' }));
    await tick();
    expect(acceptFirst).toHaveBeenCalledExactlyOnceWith('1', true);
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('several_are_asked_one_at_a_time_oldest_first', async () => {
    stores.transfers = [waiting('2', 2, ['notes.pdf']), waiting('1', 1)];
    render(FirstSend);
    await fireEvent.click(screen.getByRole('button', { name: 'No, thanks' }));
    await tick();
    expect(screen.getByRole('dialog').getAttribute('aria-label')).toContain('1 file');
  });
});

describe('an ended relation and removing a person', () => {
  it('an_ended_relation_is_greyed_and_cannot_be_sent_to', async () => {
    const places = [{ ...ANA, ended: true }];
    stores.transfers = [];
    vi.spyOn(api, 'destinations').mockResolvedValue(places);
    vi.spyOn(api, 'transfers').mockResolvedValue([]);
    const send = vi.spyOn(api, 'sendNote').mockResolvedValue('t');
    const remove = vi.spyOn(api, 'removeDestination').mockResolvedValue(undefined);
    render(Home);
    stores.destinations = places;
    await screen.findByText('Ana no longer receives sends from you');
    expect(screen.queryByRole('button', { name: 'Ana' })).toBeNull();
    await fireEvent.paste(window, { clipboardData: { getData: () => 'hello' } });
    expect(send).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByRole('button', { name: 'Remove Ana' }));
    expect(remove).toHaveBeenCalledWith('ana');
  });

  it('removing_a_person_explains_it', async () => {
    render(One, { destination: ANA, onrename: () => {}, onremoved: () => {} });
    const said =
      'You will no longer be able to send to Ana or receive from Ana. ' +
      'To do so again, you will have to add it again.';
    // Said once, in the question.
    expect(screen.queryByText(said)).toBeNull();
    await fireEvent.click(screen.getByRole('button', { name: 'Remove this device' }));
    expect(screen.getAllByText(said)).toHaveLength(1);
  });
});
