import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import App from './App.svelte';
import { api } from './lib/api';
import { fake } from './lib/api/fake';
import type { AppEvent, Destination, PairNews } from './lib/api/types';
import { putOff } from './lib/firstSend.svelte';
import { chooseLanguage } from './lib/i18n';
import { send, sending } from './lib/sending.svelte';
import { stores } from './lib/stores.svelte';
import { forgetExpired } from './screens/home/expired.svelte';

const FILE = '/home/me/Pictures/beach.jpg';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  sending.choose = null;
  sending.message = null;
  delete api.pairNews;
});

it('renders_the_app_name', async () => {
  render(App);
  expect(await screen.findByRole('img', { name: 'Homeflight' })).toBeTruthy();
});

it('files_sent_before_the_window_listens_reach_home', async () => {
  fake.sendToApp([FILE]);
  render(App);
  expect(await screen.findByRole('heading', { name: 'Where does it go?' })).toBeTruthy();
});

it('without_a_keyring_only_that_screen_shows', async () => {
  vi.spyOn(api, 'device').mockRejectedValue({ code: 'noKeyring', message: 'no keyring' });
  render(App);
  expect(await screen.findByText(/gnome-keyring/)).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Settings' })).toBeNull();
  expect(screen.queryByRole('heading', { name: /code/ })).toBeNull();
});

it('try_again_asks_the_device_again', async () => {
  const device = vi
    .spyOn(api, 'device')
    .mockRejectedValue({ code: 'noKeyring', message: 'no keyring' });
  render(App);
  expect(await screen.findByText(/gnome-keyring/)).toBeTruthy();
  await fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
  await vi.waitFor(() => expect(device).toHaveBeenCalledTimes(2));
  expect(screen.getByText(/gnome-keyring/)).toBeTruthy();
});

it('a_keyring_that_was_locked_is_opened_without_a_new_start', async () => {
  let open = false;
  const device = await api.device();
  vi.spyOn(api, 'device').mockImplementation(async () => {
    if (!open) throw { code: 'keyringLocked' };
    return device;
  });
  api.openAgain = vi.fn(async () => void (open = true));
  try {
    render(App);
    expect(await screen.findByText(/keyring is locked/)).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByRole('button', { name: 'Settings' })).toBeTruthy();
    expect(api.openAgain).toHaveBeenCalledOnce();
  } finally {
    delete api.openAgain;
  }
});

it('files_sent_to_an_open_window_reach_home', async () => {
  const listen = vi.spyOn(fake, 'onSendFiles');
  render(App);
  await vi.waitFor(() => expect(listen).toHaveBeenCalled());
  expect(screen.queryByRole('heading', { name: 'Where does it go?' })).toBeNull();
  fake.sendToApp([FILE]);
  expect(await screen.findByRole('heading', { name: 'Where does it go?' })).toBeTruthy();
});

it('the_language_is_chosen_only_by_hand', async () => {
  const told = vi.fn(async () => {});
  api.setLanguage = told;
  render(App);
  await vi.waitFor(() => expect(told).toHaveBeenLastCalledWith('en', false));
  chooseLanguage('en');
  await vi.waitFor(() => expect(told).toHaveBeenLastCalledWith('en', true));
  chooseLanguage('system');
  await vi.waitFor(() => expect(told).toHaveBeenLastCalledWith('en', false));
  delete api.setLanguage;
  localStorage.clear();
});

it('settings_lie_over_home_and_give_the_focus_back_to_the_gear', async () => {
  const send = vi.spyOn(api, 'sendNote');
  render(App);
  await screen.findByRole('button', { name: 'Send to My phone' });
  await fireEvent.click(screen.getByRole('button', { name: 'Settings' }));
  // Home is behind, out of reach: what is pasted now sends nothing.
  expect(screen.queryByRole('button', { name: 'Send to My phone' })).toBeNull();
  await fireEvent.paste(document.body, { clipboardData: { getData: () => 'https://a.example' } });
  expect(sending.choose).toBeNull();
  expect(send).not.toHaveBeenCalled();
  await fireEvent.click(screen.getByRole('button', { name: 'Done' }));
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Settings' })),
  );
});

it('a_folder_among_files_is_said_and_nothing_waits', async () => {
  render(App);
  await screen.findByRole('button', { name: 'Send to My phone' });
  fake.sendToApp([FILE, '/home/me/Pictures/']);
  expect(await screen.findAllByText(/Folders cannot be sent/)).toBeTruthy();
  expect(sending.choose).toBeNull();
});

it('a_second_selection_is_added_to_the_waiting_one', async () => {
  const other = '/home/me/Pictures/sunset.jpg';
  render(App);
  await screen.findByRole('button', { name: 'Send to My phone' });
  fake.sendToApp([FILE]);
  fake.sendToApp([other, FILE]);
  await vi.waitFor(() => expect(sending.choose).toMatchObject({ files: [FILE, other] }));
  // One refused does not take the waiting ones with it.
  fake.sendToApp(['/home/me/Pictures/']);
  expect(await screen.findAllByText(/Folders cannot be sent/)).toBeTruthy();
  expect(sending.choose).toMatchObject({ files: [FILE, other] });
});

it('a_held_send_leaves_before_quit', async () => {
  const listen = vi.spyOn(fake, 'onQuitRequested');
  const order: string[] = [];
  vi.spyOn(api, 'sendFiles').mockImplementation(async () => {
    await Promise.resolve();
    order.push('sent');
    return 't1';
  });
  vi.spyOn(api, 'quit').mockImplementation(async () => {
    order.push('quit');
  });
  render(App);
  await vi.waitFor(() => expect(listen).toHaveBeenCalled());
  const to = { id: 'ana', kind: 'person', name: 'Ana', folder: null, platform: 6, lastUsed: 0 };
  await send(to as Destination, { files: [FILE], bytes: 1 });
  fake.askToQuit();
  await vi.waitFor(() => expect(order).toEqual(['sent', 'quit']));
});

it('the_quit_of_the_tray_and_the_menu_asks_too', async () => {
  let asked = true;
  let order = () => {};
  const quit = vi.spyOn(api, 'quit');
  api.takePendingQuit = async () => {
    const was = asked;
    asked = false;
    return was;
  };
  api.onQuitAsked = async (handler) => {
    order = handler;
    return () => {};
  };
  try {
    // Asked for before the window was there.
    render(App);
    expect(await screen.findByRole('dialog', { name: /Quit Homeflight\?/ })).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByRole('dialog')).toBeNull();
    asked = true;
    order();
    await screen.findByRole('dialog');
    expect(quit).not.toHaveBeenCalled();
    // The same order again is a yes.
    asked = true;
    order();
    await vi.waitFor(() => expect(quit).toHaveBeenCalledOnce());
  } finally {
    delete api.takePendingQuit;
    delete api.onQuitAsked;
  }
});

it('home_says_that_nothing_can_be_saved', async () => {
  api.inboxRefused = async () => true;
  try {
    stores.refused = true;
    render(App);
    expect((await screen.findByRole('alert')).textContent).toContain('Nothing can be saved');
    // Not that all is ready, under it.
    await vi.waitFor(() => expect(stores.destinations.length).toBeGreaterThan(0));
    expect(screen.queryByText(/All set|All ready/)).toBeNull();
  } finally {
    delete api.inboxRefused;
    stores.refused = false;
  }
});

/** Every listener of the window, as Rust reaches them. */
function shell(): (event: AppEvent) => void {
  const handlers: ((event: AppEvent) => void)[] = [];
  const listen = fake.onEvent.bind(fake);
  vi.spyOn(api, 'onEvent').mockImplementation((handler) => {
    handlers.push(handler);
    return listen(handler);
  });
  return (event) => handlers.forEach((handler) => handler(event));
}

it('a_click_on_a_notice_goes_home_and_a_first_send_asks_again', async () => {
  const say = shell();
  render(App);
  await screen.findByRole('button', { name: 'Send to My phone' });
  fake.firstSend(['a.jpg']);
  const question = /Bea wants to send you 1 photo/;
  await screen.findByRole('heading', { name: question });
  putOff();
  await vi.waitFor(() => expect(screen.queryByRole('heading', { name: question })).toBeNull());
  await fireEvent.click(screen.getByRole('button', { name: 'Settings' }));
  say({ kind: 'noticeOpened', ask: false });
  // Home is in reach again, and what was put off stays so.
  await screen.findByRole('button', { name: 'Send to My phone' });
  expect(screen.queryByRole('heading', { name: question })).toBeNull();
  say({ kind: 'noticeOpened', ask: true });
  expect(await screen.findByRole('heading', { name: question })).toBeTruthy();
});

it('the_page_makes_no_notice_of_what_arrives', async () => {
  const told = vi.fn(async () => {});
  api.notifyFailure = told;
  render(App);
  await screen.findByRole('button', { name: 'Send to My phone' });
  fake.receive(['b.jpg']);
  await vi.waitFor(() => expect(stores.transfers.some((x) => x.names[0] === 'b.jpg')).toBe(true));
  expect(told).not.toHaveBeenCalled();
  delete api.notifyFailure;
});

it('a_question_nobody_waits_for_is_not_left_up', async () => {
  const say = shell();
  render(App);
  await screen.findByRole('button', { name: 'Send to My phone' });
  const ask = (id: string) =>
    say({
      kind: 'pairing',
      id,
      step: {
        kind: 'emojis',
        emojis: ['🐶', '🐱', '🌙', '⛵'],
        peerName: 'Ines',
        platform: 1,
        person: true,
      },
    });
  ask('one');
  await fireEvent.click(await screen.findByRole('button', { name: 'Yes, the same' }));
  // Another question has its own answer.
  ask('two');
  vi.spyOn(api, 'pairConfirm').mockReturnValue(new Promise<void>(() => {}));
  await fireEvent.click(await screen.findByRole('button', { name: 'No' }));
  await vi.waitFor(() =>
    expect(screen.queryByRole('heading', { name: 'Is this Ines?' })).toBeNull(),
  );
  // A failure is said, also before the question is on screen.
  ask('three');
  say({ kind: 'pairing', id: 'three', step: { kind: 'failed', reason: 'timeout' } });
  expect(await screen.findByRole('heading', { name: /not answer/ })).toBeTruthy();
});

it('the_menu_bar_order_for_settings_waits_for_the_window_and_opens_them', async () => {
  fake.openSettings();
  render(App);
  expect(await screen.findByRole('heading', { name: 'Settings' })).toBeTruthy();
});

it('the_menu_bar_order_for_settings_is_dropped_without_a_keyring', async () => {
  const device = vi.spyOn(api, 'device').mockRejectedValueOnce({ code: 'noKeyring' });
  fake.openSettings();
  render(App);
  await fireEvent.click(await screen.findByRole('button', { name: 'Try again' }));
  // The keyring is there now: Home comes up, not the Settings asked for before.
  await screen.findByRole('button', { name: 'Settings' });
  expect(device).toHaveBeenCalled();
  expect(screen.queryByRole('heading', { name: 'Settings' })).toBeNull();
});

/** What Rust kept while there was no window. */
function kept(news: Partial<PairNews>): void {
  api.pairNews = async () => ({ answered: [], steps: [], expired: [], ...news });
}

const PICTURES: PairNews['steps'][number]['step'] = {
  kind: 'emojis',
  emojis: ['🐶', '🐱', '🌙', '⛵'],
  peerName: 'Eva',
  platform: 1,
  person: true,
};

it('a_question_asked_before_there_was_a_window_is_shown', async () => {
  kept({ steps: [{ id: 'early', step: PICTURES, inviter: true }] });
  render(App);
  expect(
    await screen.findByRole('heading', { name: 'Does Eva show these pictures?' }),
  ).toBeTruthy();
});

it('home_says_what_ended_with_no_window', async () => {
  kept({
    answered: ['good', 'bad'],
    steps: [
      { id: 'good', step: { kind: 'paired', name: 'Eva' }, inviter: true },
      { id: 'bad', step: { kind: 'failed', reason: 'refused' }, inviter: true },
    ],
    expired: [{ id: 'old', nameHint: 'Luis', link: '', expires: 0 }],
  });
  const cancel = vi.spyOn(api, 'pairCancel');
  render(App);
  expect(await screen.findAllByText(/^They have not been joined\. The answer/)).toBeTruthy();
  expect(screen.getByText(/Eva/, { selector: '.message' })).toBeTruthy();
  // Alone it is the title, with other things pending a row.
  expect(screen.getAllByText(/nvitation for Luis/)).toBeTruthy();
  // Put away: Rust does not give it to the next window.
  forgetExpired('old');
  await vi.waitFor(() => expect(cancel).toHaveBeenCalledWith('old'));
});

it('a_failure_after_yes_and_close_is_said_on_home', async () => {
  const say = shell();
  render(App);
  await screen.findByRole('button', { name: 'Send to My phone' });
  vi.spyOn(api, 'pairConfirm').mockResolvedValue();
  say({ kind: 'pairing', id: 'gone', step: PICTURES });
  await fireEvent.click(await screen.findByRole('button', { name: 'Yes, the same' }));
  await fireEvent.click(await screen.findByRole('button', { name: 'Close' }));
  say({ kind: 'pairing', id: 'gone', step: { kind: 'failed', reason: 'timeout' } });
  expect(
    await screen.findAllByText('They have not been joined. The other device does not answer'),
  ).toBeTruthy();
});

it('the_questions_of_one_who_joined_and_of_a_device_of_mine_come_back', async () => {
  const mine = { ...PICTURES, peerName: 'Tablet', person: false };
  kept({
    steps: [
      { id: 'joined', step: PICTURES, inviter: false },
      { id: 'mine', step: mine, inviter: true },
    ],
  });
  vi.spyOn(api, 'pairConfirm').mockResolvedValue();
  render(App);
  await screen.findByRole('heading', { name: 'Does Eva show these pictures?' });
  await fireEvent.click(screen.getByRole('button', { name: 'No' }));
  await screen.findByRole('heading', { name: 'Does Tablet show these pictures?' });
});

it('a_question_that_comes_over_a_failure_is_seen', async () => {
  const say = shell();
  render(App);
  await screen.findByRole('button', { name: 'Send to My phone' });
  say({ kind: 'pairing', id: 'old', step: PICTURES });
  say({ kind: 'pairing', id: 'old', step: { kind: 'failed', reason: 'refused' } });
  expect(await screen.findByText('They have not been joined')).toBeTruthy();
  say({ kind: 'pairing', id: 'new', step: { ...PICTURES, peerName: 'Luis' } });
  expect(
    await screen.findByRole('heading', { name: 'Does Luis show these pictures?' }),
  ).toBeTruthy();
});
