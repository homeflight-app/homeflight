// What the computer's Home says and shows, once and in its place.
import { cleanup, render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from '../../lib/api';
import type { Destination, SendState, Transfer } from '../../lib/api/types';
import type { Drag } from '../../lib/drop';
import { sending } from '../../lib/sending.svelte';
import { stores } from '../../lib/stores.svelte';
import Home from '../Home.svelte';

let drag: (event: Drag) => void = () => {};
vi.mock('../../lib/drop', () => ({
  onDrop: (handler: (event: Drag) => void) => {
    drag = handler;
    return () => {};
  },
}));

const PHONE: Destination = {
  id: 'phone',
  kind: 'ownDevice',
  name: 'Phone',
  folder: null,
  platform: 6,
  lastUsed: 1,
};
const ANA: Destination = { ...PHONE, id: 'ana', kind: 'person', name: 'Ana' };

function send(state: SendState, peer = PHONE, key = 'state.waiting_on'): Transfer {
  return {
    id: 's',
    direction: 'sent',
    peer: peer.id,
    peerName: peer.name,
    names: ['a.jpg'],
    bytes: 1,
    state,
    phrase: { key, params: [['name', peer.name]] },
    updated: 1,
    folder: null,
    path: null,
    note: null,
    action: null,
  };
}

let places: Destination[];

beforeEach(() => {
  places = [PHONE, ANA];
  vi.spyOn(api, 'destinations').mockImplementation(async () => places);
  vi.spyOn(api, 'transfers').mockResolvedValue([]);
  vi.spyOn(api, 'invitations').mockResolvedValue([]);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  localStorage.clear();
  Object.assign(sending, { held: null, choose: null, lost: null });
  stores.transfers = [];
});

async function home(...transfers: Transfer[]) {
  render(Home);
  await tick();
  Object.assign(stores, { destinations: places, transfers, invitations: [] });
  await tick();
}

const title = () => screen.getByRole('heading', { level: 1 }).textContent;
const text = () => document.querySelector('main')!.textContent!;
const chip = () => document.querySelector('.chip')?.textContent!.trim();
const waiting: SendState = { kind: 'waiting', reason: { kind: 'deviceOn' } };

describe('no network', () => {
  it('is_said_after_five_seconds_and_unsaid_at_once', async () => {
    vi.useFakeTimers();
    await home();
    window.dispatchEvent(new Event('offline'));
    await vi.advanceTimersByTimeAsync(4900);
    expect(title()).toBe('All set.');
    await vi.advanceTimersByTimeAsync(200);
    expect(title()).toBe('No connection');
    expect(chip()).toBeUndefined();
    expect(text()).not.toContain('Drag a file');
    window.dispatchEvent(new Event('online'));
    await tick();
    expect(title()).toBe('All set.');
  });
});

describe('waiting is said once', () => {
  it('a_device_that_is_off', async () => {
    await home(send(waiting));
    expect(title()).toBe('Phone is not connected');
    expect(chip()).toBe('Waiting');
    expect(text()).toContain('It will be sent when the device connects.');
  });

  it('a_person_has_no_chip', async () => {
    await home(send(waiting, ANA));
    expect(title()).toBe('Waiting for Ana');
    expect(chip()).toBeUndefined();
    expect(text()).toContain('It will be sent when the device connects.');
  });

  it('the_limit_of_the_day', async () => {
    const limit: SendState = { kind: 'waiting', reason: { kind: 'quotaToday', reset: 0 } };
    await home(send(limit, PHONE, 'state.waiting_quota'));
    expect(title()).toBe('Waiting');
    expect(chip()).toBeUndefined();
    expect(text()).toContain("You have reached today's limit. The rest waits until tomorrow.");
  });
});

describe('the computer, clearer', () => {
  it('has_no_standing_hint', async () => {
    await home();
    expect(text()).not.toContain('Ctrl+V');
  });

  it('dragging_asks_where_or_says_to_let_go', async () => {
    await home();
    document.elementFromPoint = () => null;
    drag({ kind: 'over', x: 1, y: 1 });
    await tick();
    expect(title()).toBe('Where does it go?');
    places = [PHONE];
    stores.destinations = places;
    await tick();
    expect(title()).toBe('Drop to send');
  });

  it('what_is_held_is_written_under_the_line', async () => {
    await home();
    sending.held = { to: ANA, payload: { files: ['/a.jpg', '/b.jpg'], bytes: 2 } };
    await tick();
    const line = document.querySelector('main .flight')!;
    const what = screen.getByText('2 photos');
    expect(line.compareDocumentPosition(what)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });
});
