import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { version } from '../../src-tauri/tauri.conf.json';
import { api } from '../lib/api';
import type { Destination, Folder, Settings as SettingsData, Transfer } from '../lib/api/types';
import { setLanguage } from '../lib/i18n';
import Settings from './Settings.svelte';

const DEVICE = {
  name: 'Living room PC',
  identity: '0123456789abcdef',
  platform: 1,
  relayUrl: 'https://relay.homeflight.app',
};

const SETTINGS: SettingsData = {
  keepHistory: true,
  guardian: true,
  openLinks: false,
  copyTexts: false,
  openFiles: false,
};

const FOLDER: Folder = { id: 'f1', label: 'Photos', path: '/home/me/Pictures/Photos' };

const DESTINATION: Destination = {
  id: 'phone',
  kind: 'ownDevice',
  name: 'My phone',
  folder: null,
  platform: 6,
  lastUsed: 1000,
};

const LINKS = 'Open links from my devices';

beforeEach(() => {
  vi.spyOn(api, 'device').mockResolvedValue(DEVICE);
  vi.spyOn(api, 'settings').mockResolvedValue(SETTINGS);
  vi.spyOn(api, 'folders').mockResolvedValue([]);
  vi.spyOn(api, 'destinations').mockResolvedValue([DESTINATION]);
});

afterEach(() => {
  cleanup();
  setLanguage('en');
  vi.restoreAllMocks();
});

async function toggle(name: string): Promise<HTMLInputElement> {
  // Some appear once the platform is known.
  const input = (await screen.findByRole('switch', { name })) as HTMLInputElement;
  await vi.waitFor(() => expect(input.disabled).toBe(false));
  return input;
}

async function advanced(): Promise<void> {
  await fireEvent.click(screen.getByRole('button', { name: /^Advanced/ }));
}

describe('Settings', () => {
  it('a_switch_saves_at_once', async () => {
    const set = vi.spyOn(api, 'setSettings').mockResolvedValue(undefined);
    render(Settings);
    await fireEvent.click(await toggle(LINKS));
    await vi.waitFor(() => expect(set).toHaveBeenCalledWith({ ...SETTINGS, openLinks: true }));
  });

  it('a_second_switch_keeps_the_one_changed_before', async () => {
    let saved: SettingsData = { ...SETTINGS };
    vi.spyOn(api, 'settings').mockImplementation(async () => ({ ...saved }));
    vi.spyOn(api, 'setSettings').mockImplementation(async (next) => {
      saved = { ...next };
    });
    render(Settings);
    await fireEvent.click(await toggle(LINKS));
    await vi.waitFor(() => expect(saved.openLinks).toBe(true));
    await fireEvent.click(await toggle('History'));
    await vi.waitFor(() => expect(saved.keepHistory).toBe(false));
    expect(saved).toEqual({ ...SETTINGS, openLinks: true, keepHistory: false });
  });

  describe('turning the history off', () => {
    const DONE = { id: 'done', state: { kind: 'delivered', time: 1 } } as Transfer;
    const GOING = { id: 'going', state: { kind: 'sending', percent: 4 } } as Transfer;
    const question = () => screen.queryByRole('dialog', { name: 'Clear the history?' });

    it('asks_first_and_cancel_leaves_it_on', async () => {
      vi.spyOn(api, 'transfers').mockResolvedValue([GOING, DONE]);
      const set = vi.spyOn(api, 'setSettings').mockResolvedValue(undefined);
      render(Settings);
      const history = await toggle('History');
      await fireEvent.click(history);
      await vi.waitFor(() => expect(question()).toBeTruthy());
      expect(history.checked).toBe(true);
      await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
      expect(question()).toBeNull();
      expect(history.checked).toBe(true);
      expect(set).not.toHaveBeenCalled();
    });

    it('a_yes_turns_it_off_and_on_again_never_asks', async () => {
      vi.spyOn(api, 'transfers').mockResolvedValue([DONE]);
      let saved: SettingsData = { ...SETTINGS };
      vi.spyOn(api, 'settings').mockImplementation(async () => ({ ...saved }));
      vi.spyOn(api, 'setSettings').mockImplementation(async (next) => {
        saved = { ...next };
      });
      render(Settings);
      const history = await toggle('History');
      await fireEvent.click(history);
      await fireEvent.click(await screen.findByRole('button', { name: 'Clear' }));
      await vi.waitFor(() => expect(question()).toBeNull());
      expect(saved.keepHistory).toBe(false);
      expect(history.checked).toBe(false);
      await fireEvent.click(history);
      await vi.waitFor(() => expect(saved.keepHistory).toBe(true));
      expect(question()).toBeNull();
      expect(history.checked).toBe(true);
    });

    it('one_that_fails_says_so_and_it_stays_on', async () => {
      vi.spyOn(api, 'transfers').mockResolvedValue([DONE]);
      vi.spyOn(api, 'setSettings').mockRejectedValue({ code: 'io' });
      render(Settings);
      const history = await toggle('History');
      await fireEvent.click(history);
      await fireEvent.click(await screen.findByRole('button', { name: 'Clear' }));
      expect(await screen.findByText(/did.*work/)).toBeTruthy();
      expect(history.checked).toBe(true);
    });

    it('with_nothing_ended_there_is_no_question', async () => {
      vi.spyOn(api, 'transfers').mockResolvedValue([GOING]);
      const set = vi.spyOn(api, 'setSettings').mockResolvedValue(undefined);
      render(Settings);
      await fireEvent.click(await toggle('History'));
      await vi.waitFor(() => expect(set).toHaveBeenCalledWith({ ...SETTINGS, keepHistory: false }));
      expect(question()).toBeNull();
    });
  });

  it('a_switch_goes_back_when_saving_fails', async () => {
    let fail!: (error: Error) => void;
    const pending = new Promise<never>((_, reject) => {
      fail = reject;
    });
    vi.spyOn(api, 'setSettings').mockReturnValue(pending);
    render(Settings);
    const links = await toggle(LINKS);
    await fireEvent.click(links);
    expect(links.checked).toBe(true);
    fail(new Error('no space'));
    await vi.waitFor(() => expect(links.checked).toBe(false));
  });

  it('the_arrival_switches_start_off', async () => {
    render(Settings);
    for (const name of ['Copy texts from my devices']) {
      expect((await toggle(name)).checked).toBe(false);
    }
  });
  it('start_with_the_computer_is_on_and_can_be_turned_off', async () => {
    const set = vi.spyOn(api, 'setAutostart');
    render(Settings);
    const start = await toggle('Start with the computer');
    expect(start.checked).toBe(true);
    await fireEvent.click(start);
    expect(set).toHaveBeenCalledWith(false);
  });

  it('advanced_shows_the_relay_and_the_version', async () => {
    render(Settings);
    await advanced();
    expect(
      await screen.findByRole('button', { name: /^Relay Homeflight · Connected/ }),
    ).toBeTruthy();
    expect(screen.getByText(`Version ${version}`)).toBeTruthy();
    expect(screen.queryByText(/Sent directly/)).toBeNull();
  });

  it('quitting_asks_first', async () => {
    const quit = vi.spyOn(api, 'quit');
    render(Settings);
    await fireEvent.click(screen.getByRole('button', { name: 'Quit Homeflight' }));
    const dialog = screen.getByRole('dialog');
    expect(within(dialog).getByText('This computer will stop receiving.')).toBeTruthy();
    expect(quit).not.toHaveBeenCalled();
    await fireEvent.click(within(dialog).getByRole('button', { name: 'Quit Homeflight' }));
    await vi.waitFor(() => expect(quit).toHaveBeenCalledOnce());
  });

  it('the_computer_is_renamed_in_place', async () => {
    const setName = vi.spyOn(api, 'setName').mockResolvedValue(undefined);
    render(Settings);
    await fireEvent.click(await screen.findByRole('button', { name: /Living room PC/ }));
    const input = screen.getByRole('textbox') as HTMLInputElement;
    expect(input.value).toBe('Living room PC');
    await fireEvent.input(input, { target: { value: 'Study PC' } });
    await fireEvent.keyDown(input, { key: 'Enter' });
    await vi.waitFor(() => expect(setName).toHaveBeenCalledWith('Study PC'));
    expect(await screen.findByRole('button', { name: /Study PC/ })).toBeTruthy();
  });

  it('an_empty_name_restores_the_old_one', async () => {
    const setName = vi.spyOn(api, 'setName');
    render(Settings);
    await fireEvent.click(await screen.findByRole('button', { name: /Living room PC/ }));
    const input = screen.getByRole('textbox');
    await fireEvent.input(input, { target: { value: '  ' } });
    await fireEvent.blur(input);
    expect(await screen.findByRole('button', { name: /Living room PC/ })).toBeTruthy();
    expect(setName).not.toHaveBeenCalled();
  });

  it('a_folder_is_added_with_the_directory_name', async () => {
    vi.spyOn(api, 'pickFolder').mockResolvedValue('/home/me/Pictures/Holiday');
    const add = vi
      .spyOn(api, 'addFolder')
      .mockImplementation(async (path, label) => ({ id: 'f2', path, label }));
    render(Settings);
    await fireEvent.click(await screen.findByRole('button', { name: 'Add folder' }));
    await vi.waitFor(() =>
      expect(add).toHaveBeenCalledWith('/home/me/Pictures/Holiday', 'Holiday'),
    );
    expect(await screen.findByRole('button', { name: /Holiday/ })).toBeTruthy();
  });

  it('removing_asks_first', async () => {
    vi.spyOn(api, 'folders').mockResolvedValue([FOLDER]);
    const remove = vi.spyOn(api, 'removeFolder').mockResolvedValue(undefined);
    render(Settings);
    await fireEvent.click(await screen.findByRole('button', { name: /Photos/ }));
    await fireEvent.click(screen.getByRole('button', { name: 'Remove' }));
    const dialog = screen.getByRole('dialog');
    expect(
      within(dialog).getByText(
        'The folder and its files stay on this computer. Your other devices will stop seeing it.',
      ),
    ).toBeTruthy();
    expect(remove).not.toHaveBeenCalled();
    await fireEvent.click(within(dialog).getByRole('button', { name: 'Remove' }));
    expect(remove).toHaveBeenCalledWith(FOLDER.id);
    await vi.waitFor(() => expect(screen.queryByText('Photos')).toBeNull());
  });

  it('removing_a_destination_explains_the_other_side', async () => {
    const remove = vi.spyOn(api, 'removeDestination').mockResolvedValue(undefined);
    render(Settings);
    await fireEvent.click(await screen.findByRole('button', { name: /My phone/ }));
    await fireEvent.click(screen.getByRole('button', { name: 'Remove from your devices' }));
    const dialog = screen.getByRole('dialog');
    expect(
      within(dialog).getByText('If you have lost it, remove it on your other devices too.'),
    ).toBeTruthy();
    expect(remove).not.toHaveBeenCalled();
    await fireEvent.click(within(dialog).getByRole('button', { name: 'Remove' }));
    await vi.waitFor(() => expect(remove).toHaveBeenCalledWith(DESTINATION.id));
    expect(await screen.findByRole('heading', { name: 'Settings' })).toBeTruthy();
  });

  it('a_destination_is_renamed', async () => {
    const rename = vi.spyOn(api, 'renameDestination').mockResolvedValue(undefined);
    render(Settings);
    await fireEvent.click(await screen.findByRole('button', { name: /My phone/ }));
    const input = screen.getByRole('textbox');
    await fireEvent.input(input, { target: { value: 'Study phone' } });
    await fireEvent.blur(input);
    await vi.waitFor(() => expect(rename).toHaveBeenCalledWith(DESTINATION.id, 'Study phone'));
    expect(await screen.findByRole('heading', { name: 'Study phone' })).toBeTruthy();
  });

  it('switches_that_do_nothing_are_not_shown', async () => {
    vi.spyOn(api, 'device').mockResolvedValue({ ...DEVICE, platform: 2 });
    render(Settings);
    await toggle('Start with the computer');
    expect(screen.queryByRole('switch', { name: LINKS })).toBeNull();
    expect(screen.getAllByRole('switch')).toHaveLength(2);
  });
  it('keeping_what_goes_to_the_others_is_in_advanced_and_files_never_open_alone', async () => {
    const set = vi.spyOn(api, 'setSettings').mockResolvedValue(undefined);
    render(Settings);
    await toggle(LINKS);
    expect(screen.queryByRole('switch', { name: /Keep what goes|Open files/ })).toBeNull();
    await advanced();
    const keep = await screen.findByRole('switch', { name: /Keep sends/ });
    await vi.waitFor(() => expect((keep as HTMLInputElement).disabled).toBe(false));
    await fireEvent.click(keep);
    await vi.waitFor(() => expect(set).toHaveBeenCalledWith({ ...SETTINGS, guardian: false }));
  });

  it('changing_the_language_changes_the_texts', async () => {
    render(Settings);
    const select = screen.getByLabelText('Language') as HTMLSelectElement;
    expect(Array.from(select.options).map((option) => option.text)).toEqual(
      expect.arrayContaining(['Automatic', 'English', 'Español']),
    );
    await fireEvent.change(select, { target: { value: 'es' } });
    expect(await screen.findByRole('heading', { name: 'Ajustes' })).toBeTruthy();
  });

  it('a_device_has_one_row_and_its_folders_under_it', async () => {
    const folder = { ...DESTINATION, kind: 'ownFolder' as const, name: 'Study PC', platform: 1 };
    vi.spyOn(api, 'destinations').mockResolvedValue([
      { ...folder, id: 'pc/1', folder: 'Photos' },
      { ...folder, id: 'pc/2', folder: 'Music' },
    ]);
    render(Settings);
    const row = await screen.findByRole('button', { name: /Study PC/ });
    expect(row.textContent).toContain('Computer · Photos · Music');
    await fireEvent.click(row);
    // On the hidden row and, under the name, on the device's page.
    expect(screen.getAllByText('Computer · Photos · Music')).toHaveLength(2);
    expect(screen.getByRole('button', { name: 'Remove from your devices' })).toBeTruthy();
  });

  it('there_is_one_list_with_mine_first_and_a_mark_on_the_others', async () => {
    vi.spyOn(api, 'destinations').mockResolvedValue([
      { ...DESTINATION, id: 'ana', kind: 'person', name: 'Ana’s phone' },
      { ...DESTINATION, id: 'bea', kind: 'person', name: 'Bea’s phone', ended: true },
      DESTINATION,
    ]);
    render(Settings);
    const list = await screen.findByRole('region', { name: 'Destinations' });
    const rows = [...list.querySelectorAll('.row')].map((row) =>
      [...row.querySelectorAll('.title, .detail')].map((text) => text.textContent),
    );
    expect(rows).toEqual([
      ['My phone', 'Phone'],
      ['Ana’s phone', 'Someone else’s'],
      ['Bea’s phone', 'Bea’s phone no longer receives sends from you'],
    ]);
    expect(screen.queryByRole('region', { name: /People|Your devices/ })).toBeNull();
    await fireEvent.click(within(list).getByRole('button', { name: /^Ana/ }));
    // Its own page says it too.
    expect(screen.getAllByText('Someone else’s')).toHaveLength(2);
  });

  it('escape_and_back_return_to_the_row_then_close', async () => {
    const onback = vi.fn();
    render(Settings, { onback });
    const row = screen.getByRole('button', { name: /^Advanced/ });
    row.focus();
    await fireEvent.click(row);
    await fireEvent.keyDown(window, { key: 'Escape' });
    await vi.waitFor(() => expect(document.activeElement).toBe(row));
    expect(onback).not.toHaveBeenCalled();
    await fireEvent.keyDown(window, { key: 'Escape' });
    expect(onback).toHaveBeenCalledOnce();
  });

  it('done_and_a_tap_outside_close_it', async () => {
    const onback = vi.fn();
    const { container } = render(Settings, { onback });
    await fireEvent.click(screen.getByRole('heading', { name: 'Settings' }));
    expect(onback).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    await fireEvent.click(container.querySelector('.screen')!);
    expect(onback).toHaveBeenCalledTimes(2);
  });

  it('add_is_the_same_as_on_home', async () => {
    const onadd = vi.fn();
    render(Settings, { onadd });
    await fireEvent.click(screen.getByRole('button', { name: 'Add' }));
    expect(onadd).toHaveBeenCalledOnce();
  });
});
