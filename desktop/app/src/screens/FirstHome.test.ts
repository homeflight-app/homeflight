import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../App.svelte';
import { api } from '../lib/api';
import { fake } from '../lib/api/fake';
import { qrSvg } from '../lib/qr';
import { relay, tryRelay } from '../lib/relay.svelte';
import { sending } from '../lib/sending.svelte';
import { stores } from '../lib/stores.svelte';

const RELAY = { dev: false, pinCert: null, irohRelay: null, irohPinCert: null };
const PHOTO = '/home/me/Pictures/beach.jpg';
const WHERE = 'Add the device you want to send it to.';

const sheet = () => within(screen.getByRole('dialog', { name: 'Add' }));

async function open(): Promise<void> {
  render(App);
  const add = await screen.findByRole('button', { name: 'Add' });
  add.focus();
  await fireEvent.click(add);
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  Object.assign(relay, { own: null, tried: null, said: '' });
  Object.assign(sending, { choose: null, message: null });
  delete api.firewallState;
});

describe('The first Home', () => {
  it('qr_svg_is_deterministic', () => {
    const text = 'https://homeflight.app/i#example';
    const svg = qrSvg(text);
    expect(qrSvg(text)).toBe(svg);
    expect(qrSvg(`${text}-other`)).not.toBe(svg);
    expect(svg).toContain('<path');
    expect(svg).toContain('fill="#000000"');
    expect(svg).toContain('fill="#ffffff"');
  });

  // From here on the fake has no destinations.
  it('with_nothing_paired_the_app_opens_on_its_empty_home', async () => {
    for (const { id } of await fake.destinations()) await fake.removeDestination(id);
    fake.receive(['old.jpg']);
    render(App);
    expect(await screen.findByRole('heading', { name: 'Add your first device.' })).toBeTruthy();
    expect(screen.getByText(/^Install Homeflight on your phone or another computer/)).toBeTruthy();
    expect(screen.getByRole('heading', { name: 'Send to' })).toBeTruthy();
    expect(screen.getByRole('img', { name: 'Homeflight' })).toBeTruthy();
    const names = screen
      .getAllByRole('button')
      .map((b) => b.getAttribute('aria-label') ?? b.textContent!.trim());
    expect(names).toEqual(['Settings', 'Add', 'I have been invited']);
    expect(screen.queryByText('All set.')).toBeNull();
    // What came from a device that is no longer here.
    await vi.waitFor(() => expect(stores.transfers.length).toBe(1));
    expect(screen.queryByText(/old\.jpg/)).toBeNull();
  });

  it('add_asks_whose_and_mine_goes_straight_to_the_code', async () => {
    await open();
    expect(screen.getByRole('heading', { name: 'Whose device is it?' })).toBeTruthy();
    for (const door of [/^Mine/, /^Someone else’s/, /I have been invited/]) {
      expect(sheet().getByRole('button', { name: door })).toBeTruthy();
    }
    await fireEvent.click(screen.getByRole('button', { name: /^Mine/ }));
    await vi.waitFor(() => expect(document.querySelector('.qr svg path')).toBeTruthy());
    expect(await screen.findByText('123 456 789')).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Back' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Back' }));
    await vi.waitFor(() =>
      expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Add' })),
    );
  });

  it('who_is_invited_goes_straight_to_the_invitation_and_back_to_home', async () => {
    render(App);
    const link = await screen.findByRole('button', { name: 'I have been invited' });
    link.focus();
    await fireEvent.click(link);
    expect(await screen.findByRole('textbox')).toBeTruthy();
    await fireEvent.keyDown(window, { key: 'Escape' });
    await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(document.activeElement).toBe(link);
  });

  it('windows_is_announced_in_the_sheet_and_not_on_home', async () => {
    api.firewallState = async () => 'none';
    const ahead = /Windows will ask whether to allow Homeflight/;
    render(App);
    const link = await screen.findByRole('button', { name: 'I have been invited' });
    await tick();
    expect(screen.queryByText(ahead)).toBeNull();
    const start = vi.spyOn(fake, 'pairStart');
    await fireEvent.click(link);
    expect(await screen.findByText(ahead)).toBeTruthy();
    await fireEvent.click(sheet().getByRole('button', { name: 'Back' }));
    await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    await fireEvent.click(screen.getByRole('button', { name: 'Add' }));
    expect(await screen.findByText(ahead)).toBeTruthy();
    expect(start).not.toHaveBeenCalled();
  });

  it('settings_before_anything_is_joined_have_only_what_makes_sense_and_give_the_focus_back', async () => {
    const set = vi.spyOn(fake, 'setRelay');
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Settings' }));
    // Home is behind, out of reach.
    expect(screen.queryByRole('button', { name: 'Add' })).toBeNull();
    const main = screen.getAllByRole('main').at(-1)!;
    await vi.waitFor(() => expect(main.textContent).toContain('Homeflight · Connected'));
    const names = within(main)
      .getAllByRole('button')
      .map((button) => button.textContent!.trim());
    expect(names.map((name) => name.split(' ')[0])).toEqual(['Done', 'Relay']);
    const links = within(main).getAllByRole('link');
    expect(links.map((link) => link.textContent)).toEqual(['Privacy', 'Terms of use']);
    const lists = within(main).getAllByRole('combobox');
    expect(lists.map((list) => list.getAttribute('aria-label'))).toEqual(['Language', 'Theme']);
    expect(screen.queryByRole('switch')).toBeNull();
    expect(screen.getByText(/^Version \d/)).toBeTruthy();

    await fireEvent.click(screen.getByRole('button', { name: /^Relay/ }));
    await fireEvent.click(screen.getByRole('radio', { name: /^Another relay/ }));
    const field = screen.getByRole('textbox', { name: 'Relay address' });
    await fireEvent.input(field, { target: { value: 'my.example:8443' } });
    await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    expect(await screen.findByText('Connected to my.example:8443')).toBeTruthy();
    expect(set.mock.calls[0]![0].url).toBe('https://my.example:8443');

    await fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    expect(screen.getByRole('button', { name: 'Add' })).toBeTruthy();
    await vi.waitFor(() =>
      expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Settings' })),
    );
  });

  it('a_relay_that_fails_is_said_on_home_and_in_the_sheet_before_any_code', async () => {
    await fake.setRelay({ ...RELAY, url: 'https://relay.homeflight.app' });
    let fail = (): void => {};
    vi.spyOn(fake, 'setRelay').mockImplementation(
      () => new Promise((_, no) => (fail = () => no({ code: 'offline' }))),
    );
    const start = vi.spyOn(fake, 'pairStart');
    const silent = /If you go on, Homeflight’s will be used/;
    render(App);
    await screen.findByRole('button', { name: 'Add' });
    for (const door of [/^Mine/, /^Someone else’s/, /I have been invited/]) {
      void tryRelay(new URL('https://my.example'), true);
      const home = await screen.findByText('Connecting…');
      expect(home.getAttribute('aria-live')).toBe('polite');
      await fireEvent.click(screen.getByRole('button', { name: 'Add' }));
      const said = sheet().getByText('Connecting…');
      expect(said.getAttribute('aria-live')).toBe('polite');
      await fireEvent.click(sheet().getByRole('button', { name: door }));
      await tick();
      expect(start).not.toHaveBeenCalled();
      fail();
      await vi.waitFor(() => expect(said.textContent).toMatch(silent));
      // The tap was before the news: whoever goes on taps again.
      await tick();
      expect(sheet().getByRole('button', { name: door })).toBeTruthy();
      expect(start).not.toHaveBeenCalled();
      await fireEvent.click(sheet().getByRole('button', { name: 'Back' }));
      await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
      expect(screen.getByText(silent)).toBeTruthy();
    }
    await fireEvent.click(screen.getByRole('button', { name: 'Add' }));
    await fireEvent.click(screen.getByRole('button', { name: /^Mine/ }));
    await vi.waitFor(() => expect(start).toHaveBeenCalled());
  });

  it('the_link_of_home_waits_for_the_relay_too_unless_settings_came_first', async () => {
    let answer = (): void => {};
    vi.spyOn(fake, 'setRelay').mockImplementation(() => new Promise((yes) => (answer = yes)));
    render(App);
    const link = () => screen.getByRole('button', { name: 'I have been invited' });
    await screen.findByRole('button', { name: 'Add' });
    void tryRelay(new URL('https://my.example'), true);
    await fireEvent.click(link());
    await tick();
    expect(screen.queryByRole('dialog')).toBeNull();
    await fireEvent.click(screen.getByRole('button', { name: 'Settings' }));
    answer();
    await vi.waitFor(() => expect(relay.said).toBe('relay.changed'));
    await fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    await tick();
    expect(screen.queryByRole('dialog')).toBeNull();
    void tryRelay(new URL('https://my.example'), true);
    await fireEvent.click(link());
    answer();
    expect(await screen.findByRole('textbox')).toBeTruthy();
  });

  it('settings_of_the_menu_bar_open_over_the_empty_home_and_not_over_a_code', async () => {
    const order = vi.spyOn(fake, 'takePendingSettings').mockResolvedValue(true);
    let asked = (): void => {};
    vi.spyOn(fake, 'onOpenSettings').mockImplementation(async (handler) => {
      asked = handler;
      return () => {};
    });
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Done' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Add' }));
    await fireEvent.click(screen.getByRole('button', { name: /^Mine/ }));
    const before = order.mock.calls.length;
    asked();
    await vi.waitFor(() => expect(order.mock.calls.length).toBe(before + 1));
    await tick();
    expect(screen.queryByRole('heading', { name: 'Settings' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Back' })).toBeTruthy();
  });

  it('data_that_cannot_be_read_never_looks_like_an_empty_home', async () => {
    const device = vi.spyOn(fake, 'device').mockRejectedValue({ code: 'io' });
    const seen: string[] = [];
    const watch = new MutationObserver(() => seen.push(document.body.textContent!));
    watch.observe(document.body, { childList: true, subtree: true, characterData: true });
    render(App);
    expect(await screen.findByText(/Check the space and the permissions/)).toBeTruthy();
    // Nor does what is sent to the app open Home.
    fake.sendToApp([PHOTO]);
    await vi.waitFor(async () => expect(await fake.takePendingFiles()).toEqual([]));
    await new Promise((done) => setTimeout(done));
    expect(screen.getByText(/Check the space and the permissions/)).toBeTruthy();
    expect(seen.join()).not.toContain('Add your first device');
    device.mockRestore();
    // What came is still there once it opens.
    await fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByRole('heading', { name: WHERE })).toBeTruthy();
    watch.disconnect();
  });

  it('what_comes_while_a_code_is_up_waits_and_leaves_the_code', async () => {
    await open();
    await fireEvent.click(screen.getByRole('button', { name: /^Mine/ }));
    await screen.findByText('123 456 789');
    fake.sendToApp([PHOTO]);
    await vi.waitFor(async () => expect(await fake.takePendingFiles()).toEqual([]));
    await new Promise((done) => setTimeout(done));
    expect(screen.getByText('123 456 789')).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Back' }));
    await fireEvent.click(screen.getByRole('button', { name: 'Back' }));
    expect(await screen.findByRole('heading', { name: WHERE })).toBeTruthy();
  });

  // The last: from here on the fake has a device.
  it('what_is_sent_dragged_or_pasted_waits_for_the_first_device_and_then_goes', async () => {
    const send = vi.spyOn(fake, 'sendFiles');
    render(App);
    await screen.findByRole('button', { name: 'Add' });
    fake.sendToApp([PHOTO]);
    expect(await screen.findByRole('heading', { name: WHERE })).toBeTruthy();
    vi.spyOn(api, 'copiedFiles').mockResolvedValue(['/home/me/Pictures/sunset.jpg']);
    await fireEvent.paste(window, { clipboardData: { getData: () => '' } });
    expect((await screen.findAllByText('2 photos')).length).toBeGreaterThan(0);
    await fireEvent.click(screen.getByRole('button', { name: 'Add' }));
    await fireEvent.click(screen.getByRole('button', { name: /^Mine/ }));
    await fireEvent.click(await screen.findByRole('button', { name: 'Yes, the same' }));
    const place = await screen.findByRole('button', { name: 'Send to Kitchen PC' });
    expect(await screen.findByRole('heading', { name: 'Where does it go?' })).toBeTruthy();
    expect(screen.queryByText(/Add your first device/)).toBeNull();
    await vi.waitFor(() => expect(document.activeElement).toBe(place));
    await fireEvent.click(place);
    await vi.waitFor(() =>
      expect(send).toHaveBeenCalledWith(expect.any(String), [
        PHOTO,
        '/home/me/Pictures/sunset.jpg',
      ]),
    );
  });

  it('the_last_device_removed_leaves_home_as_at_first', async () => {
    render(App);
    await screen.findByRole('button', { name: 'Send to Kitchen PC' });
    for (const { id } of await fake.destinations()) await fake.removeDestination(id);
    expect(await screen.findByRole('heading', { name: 'Add your first device.' })).toBeTruthy();
  });
});
