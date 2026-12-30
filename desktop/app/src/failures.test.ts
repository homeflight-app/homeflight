// What the page says when something cannot be done, and texts and colours that nothing should show.
import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App.svelte';
import { api } from './lib/api';
import { stores } from './lib/stores.svelte';
import AddDestination from './screens/AddDestination.svelte';
import Join from './screens/pair/Join.svelte';
import InvitePerson from './screens/InvitePerson.svelte';
import Advanced from './screens/settings/Advanced.svelte';
import Arrives from './screens/settings/Arrives.svelte';
import Destination from './screens/settings/Destination.svelte';
import Name from './screens/settings/Name.svelte';
import TheApp from './screens/settings/TheApp.svelte';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  delete api.chooseInbox;
  stores.inbox = null;
  localStorage.clear();
});
beforeEach(() => vi.spyOn(console, 'error').mockImplementation(() => {}));

const click = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }));
const offline = { code: 'offline', message: 'no server' };
const failed = 'That did not work. Try again.';

it('an_invitation_without_the_server_says_to_connect_and_tries_again', async () => {
  const start = vi.spyOn(api, 'pairStart').mockRejectedValue(offline);
  const onfail = vi.fn();
  render(InvitePerson, { name: 'Ana', onfail, onback: () => {}, ondone: () => {} });
  await vi.waitFor(() => expect(onfail).toHaveBeenCalledWith('offline'));
  expect(start).toHaveBeenCalledOnce();
});

it('a_new_device_without_the_server_says_to_connect_and_tries_again', async () => {
  const start = vi.spyOn(api, 'pairStart').mockRejectedValue(offline);
  render(AddDestination, { onclose: () => {}, onasked: () => {} });
  await click(/^Mine/);
  await click('A phone or a tablet');
  expect(await screen.findByText('Connect this device to the Internet.')).toBeTruthy();
  const before = start.mock.calls.length;
  await click('Try again');
  await vi.waitFor(() => expect(start.mock.calls.length).toBeGreaterThan(before));
});

it('typed_numbers_without_the_server_say_to_connect', async () => {
  vi.spyOn(api, 'pairStart').mockRejectedValue(offline);
  const onfail = vi.fn();
  render(Join, { onasked: () => {}, onfail, onback: () => {}, onclose: () => {} });
  await fireEvent.input(screen.getByRole('textbox'), { target: { value: '123456789' } });
  await vi.waitFor(() => expect(onfail).toHaveBeenCalledWith('offline', false));
});

it('home_says_that_the_server_is_out_of_reach', async () => {
  vi.useFakeTimers();
  const diagnostics = await api.diagnostics();
  vi.spyOn(api, 'diagnostics').mockResolvedValue({ ...diagnostics, relayConnected: false });
  render(App);
  await vi.advanceTimersByTimeAsync(20_000);
  expect(screen.getAllByText('No connection').length).toBeGreaterThan(0);
  vi.useRealTimers();
});

for (const code of ['keyMissing', 'keyDamaged']) {
  it(`${code}_offers_to_start_over_and_asks_first`, async () => {
    const device = await api.device();
    let lost = true;
    vi.spyOn(api, 'device').mockImplementation(async () => {
      if (lost) throw { code };
      return device;
    });
    const over = vi.spyOn(api, 'startOver').mockImplementation(async () => void (lost = false));
    render(App);
    expect(
      await screen.findByRole('heading', { name: 'This device’s key is missing' }),
    ).toBeTruthy();
    await click('Start over');
    expect(over).not.toHaveBeenCalled();
    await click('Cancel');
    expect(over).not.toHaveBeenCalled();
    await click('Start over');
    const dialog = within(screen.getByRole('dialog'));
    await fireEvent.click(dialog.getByRole('button', { name: 'Start over' }));
    await vi.waitFor(() => expect(over).toHaveBeenCalledOnce());
    await vi.waitFor(() =>
      expect(screen.queryByRole('heading', { name: 'This device’s key is missing' })).toBeNull(),
    );
  });
}

it('data_not_understood_can_be_started_over_after_asking', async () => {
  vi.spyOn(api, 'device').mockRejectedValue({ code: 'json' });
  const over = vi.spyOn(api, 'startOver').mockResolvedValue();
  render(App);
  expect(await screen.findByText(/data cannot be read/)).toBeTruthy();
  await click('Start over');
  const dialog = within(screen.getByRole('dialog'));
  // Its key is there.
  expect(dialog.queryByText(/keyring/)).toBeNull();
  expect(dialog.getByText('You have to add your devices again.')).toBeTruthy();
  await fireEvent.click(dialog.getByRole('button', { name: 'Start over' }));
  await vi.waitFor(() => expect(over).toHaveBeenCalledOnce());
});

it('data_of_a_newer_version_says_to_update_and_offers_nothing_that_loses_it', async () => {
  const device = vi.spyOn(api, 'device').mockRejectedValue({ code: 'newer' });
  render(App);
  expect(await screen.findByText('This computer has to update Homeflight')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Start over' })).toBeNull();
  await click('Try again');
  await vi.waitFor(() => expect(device).toHaveBeenCalledTimes(2));
});

it('data_that_cannot_be_read_says_what_to_check', async () => {
  const device = vi.spyOn(api, 'device').mockRejectedValue({ code: 'io' });
  render(App);
  expect(await screen.findByText(/Check the space and the permissions/)).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Start over' })).toBeNull();
  await click('Try again');
  await vi.waitFor(() => expect(device).toHaveBeenCalledTimes(2));
});

const said = async () => expect((await screen.findByRole('alert')).textContent).toBe(failed);

it('a_folder_that_cannot_be_added_is_said', async () => {
  vi.spyOn(api, 'addFolder').mockRejectedValue({ code: 'usage' });
  render(Arrives, {
    open: null,
    onopen: () => {},
    actsAlone: false,
    settings: null,
    onchange: async () => {},
  });
  await click('Add folder');
  await said();
});

it('a_folder_that_cannot_be_removed_is_said', async () => {
  vi.spyOn(api, 'folders').mockResolvedValue([{ id: 'f1', label: 'Photos', path: '/p' }]);
  vi.spyOn(api, 'removeFolder').mockRejectedValue({ code: 'closed' });
  render(Arrives, {
    open: 'f1',
    onopen: () => {},
    actsAlone: false,
    settings: null,
    onchange: async () => {},
  });
  await fireEvent.click(await screen.findByRole('button', { name: 'Remove' }));
  const dialog = within(screen.getByRole('dialog'));
  await fireEvent.click(dialog.getByRole('button', { name: 'Remove' }));
  await said();
});

it('a_folder_for_arrivals_that_cannot_be_used_is_said', async () => {
  stores.inbox = { path: '/d/Homeflight', standard: '/d/Homeflight' };
  api.chooseInbox = async () => Promise.reject({ code: 'usage' });
  render(Advanced);
  await click(/^Save files in/);
  await said();
});

const ANA = {
  id: 'ana',
  kind: 'person' as const,
  name: 'Ana',
  folder: null,
  platform: 6,
  lastUsed: 1,
};

it('a_destination_that_cannot_be_removed_is_said', async () => {
  vi.spyOn(api, 'removeDestination').mockRejectedValue({ code: 'closed' });
  const onremoved = vi.fn();
  render(Destination, { destination: ANA, onrename: () => {}, onremoved });
  await click('Remove this device');
  const dialog = within(screen.getByRole('dialog'));
  await fireEvent.click(dialog.getByRole('button', { name: 'Remove' }));
  await said();
  expect(onremoved).not.toHaveBeenCalled();
});

it('a_name_that_cannot_be_saved_is_said_and_the_old_one_returns', async () => {
  render(Name, { value: 'Ana', onsave: async () => Promise.reject({ code: 'closed' }) });
  const input = screen.getByRole('textbox') as HTMLInputElement;
  await fireEvent.input(input, { target: { value: 'Bea' } });
  await fireEvent.blur(input);
  await said();
  expect(input.value).toBe('Ana');
});

for (const [what, answer] of [
  ['that_cannot_be_changed', () => Promise.resolve(null)],
  ['that_the_system_does_not_tell', () => Promise.reject({ code: 'autostart' })],
] as const) {
  it(`a_start_with_the_computer_${what}_has_no_row`, async () => {
    const asked = vi.spyOn(api, 'autostart').mockImplementation(answer);
    render(TheApp, {
      language: 'system',
      onlanguage: () => {},
      settings: null,
      onchange: async () => {},
    });
    await vi.waitFor(() => expect(asked).toHaveBeenCalled());
    await vi.waitFor(() => expect(screen.queryByText(/Start with/i)).toBeNull());
  });
}

it('nothing_is_shaded_and_the_focus_rings_are_those_of_the_design', () => {
  const css = import.meta.glob<string>(
    './{lib/ui/{Dialog,Sheet},screens/settings/{Choice,Name},screens/pair/Page}.svelte',
    { query: '?raw', import: 'default', eager: true },
  );
  const of = (name: string) => css[Object.keys(css).find((path) => path.endsWith(name))!]!;
  expect(of('Dialog.svelte') + of('Sheet.svelte')).not.toContain('box-shadow');
  for (const name of ['Choice.svelte', 'Name.svelte']) {
    expect(of(name)).toMatch(/outline: var\(--focus-width\) solid/);
    expect(of(name)).toContain('outline-offset: 2px');
  }
  expect(of('Page.svelte')).not.toContain('opacity: 0.55');
});

const catalogues = import.meta.glob<Record<string, string>>('../../../i18n/*.json', {
  import: 'default',
  eager: true,
});

it('the_desktop_does_not_ask_to_tap', () => {
  const page = import.meta.glob<string>('./screens/home/{Sentence,Pending}.svelte', {
    query: '?raw',
    import: 'default',
    eager: true,
  });
  for (const code of Object.values(page)) expect(code).toContain("t('state.needs_you_desktop'");
  const notices = import.meta.glob<string>('../src-tauri/src/notices.rs', {
    query: '?raw',
    import: 'default',
    eager: true,
  });
  expect(Object.values(notices).join()).toContain('"invite.opened_desktop"');
});

it('the_menus_of_the_file_managers_come_from_the_catalogues', () => {
  const menus = import.meta.glob<string>('../src-tauri/src/menus.rs', {
    query: '?raw',
    import: 'default',
    eager: true,
  });
  expect(Object.values(menus).join()).not.toContain('con Homeflight');
});

it('no_text_is_left_that_nothing_shows', () => {
  expect(Object.keys(catalogues)).toHaveLength(7);
  for (const texts of Object.values(catalogues)) {
    expect(texts).not.toHaveProperty(['invite.price']);
    expect(texts).not.toHaveProperty(['settings.more_hint']);
  }
});
