import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from 'vitest';
import { api } from '../lib/api';
import type { Destination } from '../lib/api/types';
import type { Drag } from '../lib/drop';
import { sending } from '../lib/sending.svelte';
import { stores } from '../lib/stores.svelte';
import Home from './Home.svelte';

let drag: (event: Drag) => void = () => {};
vi.mock('../lib/drop', () => ({
  onDrop: (handler: (event: Drag) => void) => {
    drag = handler;
    return () => {};
  },
}));

const PHONE: Destination = {
  id: 'phone',
  kind: 'ownDevice',
  name: 'Zeta phone',
  folder: null,
  platform: 6,
  lastUsed: 20,
};
const ANA: Destination = { ...PHONE, id: 'ana', kind: 'person', name: 'Ana' };

const PHOTO = '/home/me/Pictures/beach.jpg';

let places: Destination[];
let sendFiles: MockInstance<typeof api.sendFiles>;
let sendNote: MockInstance<typeof api.sendNote>;

beforeEach(() => {
  places = [PHONE, ANA];
  vi.spyOn(api, 'destinations').mockImplementation(async () => places);
  vi.spyOn(api, 'transfers').mockResolvedValue([]);
  vi.spyOn(api, 'pickFiles').mockResolvedValue([PHOTO]);
  sendFiles = vi.spyOn(api, 'sendFiles').mockResolvedValue('t1');
  sendNote = vi.spyOn(api, 'sendNote').mockResolvedValue('t2');
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  localStorage.clear();
  Object.assign(sending, {
    held: null,
    choose: null,
    message: null,
    undoable: null,
    lost: null,
    copied: null,
  });
});

async function ready() {
  render(Home);
  // The store loads once for the whole file.
  stores.destinations = places;
  return screen.findByRole('button', { name: 'Send to Zeta phone' });
}

function paste(text: string) {
  return fireEvent.paste(window, { clipboardData: { getData: () => text } });
}

function under(element: Element | null) {
  document.elementFromPoint = () => element;
}

/** Home with nobody to send to; the store loads once for the whole file. */
async function alone(): Promise<HTMLElement> {
  places = [];
  render(Home);
  stores.destinations = [];
  await screen.findByRole('heading', { name: 'Add your first device.' });
  return document.querySelector('main')!;
}

describe('Home with nothing paired', () => {
  const WHERE = 'Add the device you want to send it to.';

  it('files_dropped_anywhere_wait_and_their_number_is_said', async () => {
    under(await alone());
    drag({ kind: 'over', x: 1, y: 1 });
    expect(await screen.findByRole('heading', { name: WHERE })).toBeTruthy();
    drag({ kind: 'drop', x: 1, y: 1, paths: [PHOTO, '/home/me/Pictures/b.jpg'] });
    await vi.waitFor(() => expect(sending.choose).toMatchObject({ files: { length: 2 } }));
    expect(screen.getByRole('heading', { name: WHERE })).toBeTruthy();
    // On screen, and in the region that is read aloud.
    expect(screen.getAllByText('2 photos')).toHaveLength(2);
    expect(sendFiles).not.toHaveBeenCalled();
  });

  it('a_text_pasted_or_dragged_waits_too', async () => {
    await alone();
    await paste('hello');
    expect(sending.choose).toEqual({ note: { kind: 'text', text: 'hello' } });
    expect(await screen.findByRole('heading', { name: WHERE })).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    await fireEvent.drop(window, { dataTransfer: { getData: () => 'dragged' } });
    expect(sending.choose).toEqual({ note: { kind: 'text', text: 'dragged' } });
  });

  it('with_an_invitation_out_it_is_the_usual_home', async () => {
    await alone();
    stores.invitations = [{ id: 'i', nameHint: 'Ana', link: '', expires: 2e9 }];
    expect(await screen.findByRole('heading', { name: /invitation for Ana/ })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'I have been invited' })).toBeNull();
    stores.invitations = [];
  });

  it('nothing_is_said_of_a_first_device_before_the_list_is_read', async () => {
    const device = stores.device;
    stores.device = null;
    stores.destinations = [];
    render(Home);
    expect(screen.queryByText('Add your first device.')).toBeNull();
    stores.device = device;
  });
});

describe('Home', () => {
  it('a_click_on_a_place_sends_what_was_picked', async () => {
    await fireEvent.click(await ready());
    await vi.waitFor(() => expect(sendFiles).toHaveBeenCalledWith('phone', [PHOTO]));
  });

  it('a_drop_on_a_place_sends_there', async () => {
    under(await ready());
    drag({ kind: 'over', x: 1, y: 1 });
    expect(await screen.findByText('Drop to send')).toBeTruthy();
    drag({ kind: 'drop', paths: [PHOTO], x: 1, y: 1 });
    await vi.waitFor(() => expect(sendFiles).toHaveBeenCalledWith('phone', [PHOTO]));
  });

  it('a_drop_outside_a_place_asks_where', async () => {
    await ready();
    under(document.querySelector('main')!);
    drag({ kind: 'drop', paths: [PHOTO], x: 1, y: 1 });
    expect((await screen.findAllByText('Where does it go?')).length).toBeGreaterThan(0);
    expect(screen.getByText('beach.jpg')).toBeTruthy();
    expect(sendFiles).not.toHaveBeenCalled();
  });

  it('a_paste_of_a_copied_file_is_a_drop', async () => {
    places = [PHONE];
    await ready();
    const data: Record<string, string> = { 'text/uri-list': 'file:///home/me/Pictures/beach.jpg' };
    await fireEvent.paste(window, {
      clipboardData: { getData: (type: string) => data[type] ?? '', types: ['text/uri-list'] },
    });
    await vi.waitFor(() => expect(sendFiles).toHaveBeenCalledWith('phone', [PHOTO]));
  });

  it('a_pasted_path_is_text_and_an_address_that_is_none_too', async () => {
    places = [PHONE];
    await ready();
    const inspect = vi.spyOn(api, 'inspect');
    await paste(PHOTO);
    await vi.waitFor(() =>
      expect(sendNote).toHaveBeenCalledWith('phone', { kind: 'text', text: PHOTO }),
    );
    await paste('file://%');
    await paste('https://a:b');
    await vi.waitFor(() =>
      expect(sendNote).toHaveBeenCalledWith('phone', { kind: 'text', text: 'https://a:b' }),
    );
    expect(inspect).not.toHaveBeenCalled();
    expect(sendFiles).not.toHaveBeenCalled();
  });

  it('a_pasted_address_that_is_none_waits_as_text', async () => {
    await ready();
    await paste('https://a:b');
    expect(await screen.findByRole('heading', { name: 'Where does it go?' })).toBeTruthy();
    expect(screen.getByText('A text')).toBeTruthy();
  });

  it('a_double_click_sends_what_waits_and_asks_for_nothing_else', async () => {
    const pick = vi.spyOn(api, 'pickFiles');
    const place = await ready();
    await paste('hello');
    await fireEvent.click(place, { detail: 1 });
    await fireEvent.click(place, { detail: 2 });
    expect(sendNote).toHaveBeenCalledOnce();
    expect(pick).not.toHaveBeenCalled();
  });

  it('only_one_file_dialog_is_open_at_a_time', async () => {
    let close: (paths: string[]) => void = () => {};
    const pick = vi
      .spyOn(api, 'pickFiles')
      .mockImplementation(() => new Promise((done) => (close = done)));
    const place = await ready();
    await fireEvent.click(place);
    await fireEvent.click(screen.getByRole('button', { name: 'Send to Ana' }));
    expect(pick).toHaveBeenCalledOnce();
    close([]);
    await tick();
    await fireEvent.click(place);
    await vi.waitFor(() => expect(pick).toHaveBeenCalledTimes(2));
    close([]);
  });

  it('what_waits_for_a_place_is_not_thrown_away_by_a_drop', async () => {
    const place = await ready();
    await paste('hello');
    under(place);
    drag({ kind: 'drop', paths: [PHOTO], x: 1, y: 1 });
    await vi.waitFor(() => expect(sendFiles).toHaveBeenCalledWith('phone', [PHOTO]));
    expect(sending.choose).toEqual({ note: { kind: 'text', text: 'hello' } });
  });

  it('a_paste_with_one_destination_sends_a_link', async () => {
    places = [PHONE];
    await ready();
    await paste('https://example.com/a');
    expect(sendNote).toHaveBeenCalledWith('phone', {
      kind: 'link',
      url: 'https://example.com/a',
    });
  });

  it('a_paste_with_two_destinations_asks_where', async () => {
    const phone = await ready();
    await paste('hello');
    expect(screen.getByRole('heading', { name: 'Where does it go?' })).toBeTruthy();
    expect(sendNote).not.toHaveBeenCalled();
    await fireEvent.click(phone);
    expect(sendNote).toHaveBeenCalledWith('phone', { kind: 'text', text: 'hello' });
  });

  it('escape_leaves_choose', async () => {
    await ready();
    await paste('hello');
    await fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('heading', { name: 'Where does it go?' })).toBeNull();
  });

  it('a_person_is_held_four_seconds', async () => {
    await ready();
    vi.useFakeTimers();
    const click = async () => {
      await fireEvent.click(screen.getByRole('button', { name: 'Send to Ana' }));
      await vi.advanceTimersByTimeAsync(0);
    };

    await click();
    expect(screen.getByRole('heading', { name: 'Sending to Ana' })).toBeTruthy();
    expect(document.activeElement?.textContent?.trim()).toBe('Undo');
    await vi.advanceTimersByTimeAsync(3000);
    expect(sendFiles).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByRole('button', { name: 'Undo' }));
    await vi.advanceTimersByTimeAsync(5000);
    expect(sendFiles).not.toHaveBeenCalled();

    await click();
    await vi.advanceTimersByTimeAsync(3999);
    expect(sendFiles).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(sendFiles).toHaveBeenCalledOnce();
    expect(localStorage.getItem('hf.holding')).toBeNull();
  });

  it('a_hold_cut_short_is_told', async () => {
    localStorage.setItem('hf.holding', 'Ana');
    await ready();
    expect(screen.getByRole('heading', { name: 'It could not be sent to Ana' })).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Dismiss' }));
    expect(localStorage.getItem('hf.holding')).toBeNull();
  });

  it('an_own_device_is_sent_at_once', async () => {
    await ready();
    vi.useFakeTimers();
    await fireEvent.click(screen.getByRole('button', { name: 'Send to Zeta phone' }));
    await vi.advanceTimersByTimeAsync(0);
    expect(sendFiles).toHaveBeenCalledOnce();
    expect(sending.held).toBeNull();
    expect(sending.undoable).toBe('t1');
    await vi.advanceTimersByTimeAsync(4000);
    expect(sending.undoable).toBeNull();
  });

  it('a_blocked_forecast_sends_nothing', async () => {
    vi.spyOn(api, 'forecast').mockResolvedValue({
      blocked: true,
      phrases: [{ key: 'send.unreadable', params: [] }],
    });
    await ready();
    vi.useFakeTimers();
    await fireEvent.click(screen.getByRole('button', { name: 'Send to Ana' }));
    await vi.advanceTimersByTimeAsync(5000);
    expect(sendFiles).not.toHaveBeenCalled();
    expect(document.querySelector('.message')?.textContent).toContain('cannot be read');
  });

  it('todays_limit_does_not_drop_a_send', async () => {
    vi.spyOn(api, 'forecast').mockResolvedValue({
      blocked: true,
      phrases: [{ key: 'plan.quota_today', params: [] }],
    });
    await ready();
    vi.useFakeTimers();
    await fireEvent.click(screen.getByRole('button', { name: 'Send to Ana' }));
    await vi.advanceTimersByTimeAsync(5000);
    expect(sendFiles).toHaveBeenCalledOnce();
  });

  it('a_send_the_engine_blocks_says_why', async () => {
    sendFiles.mockRejectedValue({ code: 'blocked' });
    vi.spyOn(api, 'forecast').mockResolvedValue({
      blocked: true,
      phrases: [{ key: 'send.unreadable', params: [] }],
    });
    await fireEvent.click(await ready());
    await vi.waitFor(() =>
      expect(document.querySelector('.message')?.textContent).toContain('cannot be read'),
    );
  });

  it('a_send_without_room_here_says_so', async () => {
    sendFiles.mockRejectedValue({ code: 'noSpace' });
    await fireEvent.click(await ready());
    await vi.waitFor(() =>
      expect(document.querySelector('.message')?.textContent).toContain('no space on this device'),
    );
  });

  it('the_gear_opens_settings', async () => {
    const onsettings = vi.fn();
    render(Home, { onsettings });
    await fireEvent.click(screen.getByRole('button', { name: 'Settings' }));
    expect(onsettings).toHaveBeenCalledOnce();
  });

  it('only_http_and_https_are_links', async () => {
    places = [PHONE];
    await ready();
    await paste('ftp://example.com/a');
    expect(sendNote).toHaveBeenCalledWith('phone', { kind: 'text', text: 'ftp://example.com/a' });
  });

  it('a_dropped_folder_is_refused', async () => {
    under(await ready());
    drag({ kind: 'drop', paths: ['/home/me/Pictures/'], x: 1, y: 1 });
    await vi.waitFor(() =>
      expect(document.querySelector('.message')?.textContent).toContain('Folders cannot be sent'),
    );
    expect(sendFiles).not.toHaveBeenCalled();
  });

  it('open_folder_is_asked_by_id', async () => {
    const open = vi.spyOn(api, 'openFolder').mockResolvedValue(undefined);
    await ready();
    stores.transfers = [
      {
        id: 'r1',
        direction: 'received',
        peer: 'phone',
        peerName: 'Zeta phone',
        names: ['a.jpg'],
        bytes: 1,
        state: { kind: 'delivered', time: 0 },
        phrase: { key: 'state.delivered', params: [['time', '0']] },
        updated: Math.floor(Date.now() / 1000),
        folder: 'Photos',
        path: '/home/me/Pictures/Photos',
        note: null,
        action: null,
      },
    ];
    await fireEvent.click(await screen.findByRole('button', { name: /Open folder/ }));
    expect(open).toHaveBeenCalledWith('r1');
    stores.transfers = [];
  });
});

it('a_device_that_joined_by_itself_is_said_that_day', async () => {
  await ready();
  const said = /Kitchen has joined your devices/;
  const now = Math.floor(Date.now() / 1000);
  stores.newDevice = { name: 'Kitchen', at: now - 2 * 86400 };
  await tick();
  expect(screen.queryAllByText(said)).toHaveLength(0);
  stores.newDevice = { name: 'Kitchen', at: now };
  expect((await screen.findAllByText(said)).length).toBeGreaterThan(0);
  stores.newDevice = null;
});
