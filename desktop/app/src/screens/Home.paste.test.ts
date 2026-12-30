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
const PHOTO = '/home/me/Pictures/beach.jpg';

let sendFiles: MockInstance<typeof api.sendFiles>;
let sendNote: MockInstance<typeof api.sendNote>;

beforeEach(async () => {
  vi.spyOn(api, 'destinations').mockResolvedValue([PHONE]);
  vi.spyOn(api, 'transfers').mockResolvedValue([]);
  sendFiles = vi.spyOn(api, 'sendFiles').mockResolvedValue('t1');
  sendNote = vi.spyOn(api, 'sendNote').mockResolvedValue('t2');
  render(Home);
  // The store loads once for the whole file.
  stores.destinations = [PHONE];
  await screen.findByRole('button', { name: 'Send to Zeta phone' });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  localStorage.clear();
  Object.assign(sending, { held: null, choose: null, message: null, undoable: null, lost: null });
});

function paste(text: string) {
  return fireEvent.paste(window, { clipboardData: { getData: () => text } });
}

describe('A paste on Home', () => {
  it('a_copied_file_the_page_is_not_shown_is_asked_of_the_system', async () => {
    const ask = vi.spyOn(api, 'copiedFiles').mockResolvedValue([PHOTO]);
    // WebKitGTK: the paste comes empty.
    await paste('');
    await vi.waitFor(() => expect(sendFiles).toHaveBeenCalledWith('phone', [PHOTO]));
    await paste('hello');
    await vi.waitFor(() => expect(sendNote).toHaveBeenCalledOnce());
    expect(ask).toHaveBeenCalledOnce();
  });

  it('a_copied_folder_is_refused_as_a_dropped_one', async () => {
    vi.spyOn(api, 'copiedFiles').mockResolvedValue(['/home/me/Pictures']);
    const path = '/home/me/Pictures';
    vi.spyOn(api, 'inspect').mockResolvedValue([{ path, bytes: 0, isDir: true, readable: true }]);
    await fireEvent.paste(window, {
      clipboardData: { getData: () => 'Pictures', types: ['text/plain', 'Files'], files: [] },
    });
    await vi.waitFor(() => expect(sending.message).toMatch(/folder/i));
    expect(sendFiles).not.toHaveBeenCalled();
    expect(sendNote).not.toHaveBeenCalled();
  });

  it('a_copied_text_that_is_the_address_of_a_file_is_text', async () => {
    const text = `file://${PHOTO}`;
    await fireEvent.paste(window, {
      clipboardData: {
        getData: (type: string) => (type === 'text/plain' ? text : ''),
        types: ['text/plain'],
      },
    });
    await vi.waitFor(() => expect(sendNote).toHaveBeenCalledWith('phone', { kind: 'text', text }));
    expect(sendFiles).not.toHaveBeenCalled();
  });

  it('a_paste_key_held_down_sends_once', async () => {
    const press = async (repeat: boolean) => {
      await fireEvent.keyDown(window, { key: 'v', ctrlKey: true, repeat });
      await paste('hello');
    };
    await press(false);
    await press(true);
    await press(true);
    expect(sendNote).toHaveBeenCalledOnce();
    await fireEvent.keyUp(window, { key: 'v' });
    // From a menu, with no key.
    await paste('hello');
    await press(false);
    expect(sendNote).toHaveBeenCalledTimes(3);
  });

  it('the_name_of_a_copied_file_is_never_sent_as_text', async () => {
    const ask = vi.spyOn(api, 'copiedFiles').mockResolvedValue([]);
    const files = [new File(['x'], 'beach.jpg', { type: 'image/jpeg' })];
    await fireEvent.paste(window, {
      clipboardData: { getData: () => 'beach.jpg', types: ['text/plain', 'Files'], files },
    });
    expect(await screen.findAllByText(/^Drag files onto a destination/)).not.toHaveLength(0);
    ask.mockRejectedValue(new Error('no clipboard'));
    await paste('');
    await tick();
    expect(sendNote).not.toHaveBeenCalled();
    expect(sendFiles).not.toHaveBeenCalled();
  });

  it('nothing_goes_while_a_page_or_a_question_lies_over_it', async () => {
    // The button pressed there is gone, and nothing has the focus.
    const question = document.body.appendChild(document.createElement('dialog'));
    question.setAttribute('open', '');
    await paste('a secret');
    question.remove();
    cleanup();
    render(Home, { covered: true });
    await screen.findByRole('button', { name: 'Send to Zeta phone' });
    await paste('a secret');
    expect(sendNote).not.toHaveBeenCalled();
    cleanup();
    render(Home);
    await paste('hello');
    await vi.waitFor(() => expect(sendNote).toHaveBeenCalledOnce());
  });
});
