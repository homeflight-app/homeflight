// What is pasted or dropped goes to the place it was meant for, and to no other.
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from 'vitest';
import { api } from '../lib/api';
import type { Destination } from '../lib/api/types';
import { sending } from '../lib/sending.svelte';
import { stores } from '../lib/stores.svelte';
import Home from './Home.svelte';

const PHONE: Destination = {
  id: 'phone',
  kind: 'ownDevice',
  name: 'Zeta phone',
  folder: null,
  platform: 6,
  lastUsed: 20,
};
const LAPTOP: Destination = { ...PHONE, id: 'laptop', name: 'Laptop' };
const PHOTO = '/home/me/Pictures/beach.jpg';
const TEXT = 'https://example.com/a';
const LINK = { kind: 'link', url: TEXT };

let sendFiles: MockInstance<typeof api.sendFiles>;
let sendNote: MockInstance<typeof api.sendNote>;

beforeEach(async () => {
  vi.spyOn(api, 'destinations').mockResolvedValue([PHONE, LAPTOP]);
  vi.spyOn(api, 'transfers').mockResolvedValue([]);
  vi.spyOn(api, 'copiedFiles').mockResolvedValue([]);
  sendFiles = vi.spyOn(api, 'sendFiles').mockResolvedValue('t1');
  sendNote = vi.spyOn(api, 'sendNote').mockResolvedValue('t2');
  render(Home);
  // The store loads once for the whole file.
  stores.destinations = [PHONE, LAPTOP];
  await screen.findByRole('button', { name: 'Send to Laptop' });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  localStorage.clear();
  Object.assign(sending, { held: null, choose: null, message: null, undoable: null, lost: null });
});

const place = (name: string) => screen.getByRole('button', { name: `Send to ${name}` });

/** The place `name` lies at x = 10 and nothing else does. */
function lay(name: string): void {
  const found = place(name);
  document.elementFromPoint = (x, y) => (x === 10 && y === 20 ? found : document.body);
}

/** jsdom has no drag events of its own with a position and data. */
function textEvent(type: 'dragover' | 'drop', x: number, text: string, types = ['text/plain']) {
  const event = new Event(type, { bubbles: true, cancelable: true });
  Object.assign(event, {
    clientX: x,
    clientY: 20,
    dataTransfer: { types, getData: () => text },
  });
  window.dispatchEvent(event);
  return event;
}

describe('Text dragged over Home', () => {
  it('dropped_on_a_place_goes_to_that_one_only', async () => {
    lay('Laptop');
    expect(textEvent('dragover', 10, '').defaultPrevented).toBe(true);
    await tick();
    expect(await screen.findByText('Drop to send')).toBeTruthy();
    // Or the webview opens a dropped address over the app.
    expect(textEvent('drop', 10, ` ${TEXT} `).defaultPrevented).toBe(true);
    await vi.waitFor(() => expect(sendNote).toHaveBeenCalled());
    expect(sendNote.mock.calls).toEqual([['laptop', LINK]]);
    expect(sendFiles).not.toHaveBeenCalled();
  });

  it('dropped_outside_a_place_is_neither_sent_nor_kept', async () => {
    lay('Laptop');
    textEvent('drop', 11, TEXT);
    await tick();
    expect(sendNote).not.toHaveBeenCalled();
    expect(sending.choose).toBeNull();
  });

  it('that_is_blank_sends_nothing', () => {
    lay('Laptop');
    textEvent('drop', 10, '  \n ');
    expect(sendNote).not.toHaveBeenCalled();
  });

  it('that_is_not_text_lights_no_place', async () => {
    lay('Laptop');
    textEvent('dragover', 10, '', ['Files']);
    await tick();
    expect(screen.queryByText('Drop to send')).toBeNull();
  });
});

describe('A paste with two places', () => {
  it('of_a_file_waits_and_goes_only_where_the_user_says', async () => {
    await fireEvent.paste(window, {
      clipboardData: {
        getData: (type: string) => (type === 'text/uri-list' ? `file://${PHOTO}` : ''),
        types: ['text/uri-list'],
      },
    });
    await screen.findByRole('heading', { name: 'Where does it go?' });
    expect(sendFiles).not.toHaveBeenCalled();
    await fireEvent.click(place('Laptop'));
    await vi.waitFor(() => expect(sendFiles).toHaveBeenCalled());
    expect(sendFiles.mock.calls).toEqual([['laptop', [PHOTO]]]);
    expect(sendNote).not.toHaveBeenCalled();
    expect(sending.choose).toBeNull();
  });

  it('of_text_goes_only_where_the_user_says', async () => {
    await fireEvent.paste(window, { clipboardData: { getData: () => TEXT } });
    await fireEvent.click(place('Laptop'));
    expect(sendNote.mock.calls).toEqual([['laptop', LINK]]);
    expect(sendFiles).not.toHaveBeenCalled();
  });

  it('in_a_field_is_the_field_s', async () => {
    const field = document.body.appendChild(document.createElement('input'));
    await fireEvent.paste(field, { clipboardData: { getData: () => TEXT } });
    field.remove();
    expect(sending.choose).toBeNull();
    expect(sendNote).not.toHaveBeenCalled();
  });
});
