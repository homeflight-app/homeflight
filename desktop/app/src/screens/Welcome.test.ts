import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../App.svelte';
import { fake } from '../lib/api/fake';
import { qrSvg } from '../lib/qr';
import { relay, tryRelay } from '../lib/relay.svelte';
import Welcome from './Welcome.svelte';

const RELAY = { dev: false, pinCert: null, irohRelay: null, irohPinCert: null };

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  Object.assign(relay, { own: null, tried: null, said: '' });
});

describe('Welcome', () => {
  it('qr_svg_is_deterministic', () => {
    const text = 'https://homeflight.app/i#example';
    const svg = qrSvg(text);
    expect(qrSvg(text)).toBe(svg);
    expect(qrSvg(`${text}-other`)).not.toBe(svg);
    expect(svg).toContain('<path');
    expect(svg).toContain('fill="#000000"');
    expect(svg).toContain('fill="#ffffff"');
  });

  it('the_first_start_has_three_doors_and_a_computer_shows', async () => {
    render(Welcome);
    expect(screen.getByRole('heading', { name: 'Send photos and files' })).toBeTruthy();
    expect(screen.getByText('Whose is the other device?')).toBeTruthy();
    expect(screen.getByRole('button', { name: /^Someone else’s/ })).toBeTruthy();
    expect(screen.getByRole('button', { name: /I have been invited/ })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Back' })).toBeNull();
    await fireEvent.click(screen.getByRole('button', { name: /^Mine/ }));
    await vi.waitFor(() => expect(document.querySelector('.qr svg path')).toBeTruthy());
    expect(await screen.findByText('123 456 789')).toBeTruthy();
  });

  // From here on the fake has no destinations.
  it('app_shows_welcome_when_there_is_no_destination', async () => {
    for (const destination of await fake.destinations()) {
      await fake.removeDestination(destination.id);
    }
    render(App);
    expect(await screen.findByRole('heading', { name: 'Send photos and files' })).toBeTruthy();
  });

  it('settings_before_anything_is_joined_have_only_what_makes_sense_and_give_the_focus_back', async () => {
    const set = vi.spyOn(fake, 'setRelay');
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Settings' }));
    // The first page is behind, out of reach.
    expect(screen.queryByRole('button', { name: /^Mine/ })).toBeNull();
    const main = screen.getByRole('main');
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
    expect(screen.getByRole('button', { name: /^Mine/ })).toBeTruthy();
    await vi.waitFor(() =>
      expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Settings' })),
    );
  });

  it('a_relay_that_fails_with_settings_closed_is_said_before_any_code', async () => {
    await fake.setRelay({ ...RELAY, url: 'https://relay.homeflight.app' });
    let fail = (): void => {};
    vi.spyOn(fake, 'setRelay').mockImplementation(
      () => new Promise((_, no) => (fail = () => no({ code: 'offline' }))),
    );
    const start = vi.spyOn(fake, 'pairStart');
    const choose = async () => {
      await fireEvent.click(await screen.findByRole('button', { name: 'Settings' }));
      if (screen.queryAllByRole('radio').length === 0)
        await fireEvent.click(screen.getByRole('button', { name: /^Relay/ }));
      await fireEvent.click(screen.getByRole('radio', { name: /^Another relay/ }));
      const field = screen.getByRole('textbox', { name: 'Relay address' });
      await fireEvent.input(field, { target: { value: 'my.example' } });
      await fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
      await fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    };
    const silent = () => screen.queryByText(/If you go on, Homeflight’s will be used/);
    render(App);
    for (const door of [/^Mine/, /^Someone else’s/, /I have been invited/]) {
      await choose();
      expect(screen.getByText('Connecting…')).toBeTruthy();
      expect(silent()).toBeNull();
      await fireEvent.click(screen.getByRole('button', { name: door }));
      await tick();
      expect(start).not.toHaveBeenCalled();
      fail();
      await vi.waitFor(() => expect(silent()).toBeTruthy());
      // The tap was before the news: whoever goes on taps again.
      await tick();
      expect(screen.getByRole('button', { name: door })).toBeTruthy();
      expect(start).not.toHaveBeenCalled();
    }
    await fireEvent.click(screen.getByRole('button', { name: /^Mine/ }));
    await vi.waitFor(() => expect(start).toHaveBeenCalled());
    await fireEvent.click(screen.getByRole('button', { name: 'Back' }));
  });

  it('a_door_waits_for_the_relay_and_opens_when_it_answers_unless_settings_came_back', async () => {
    let answer = (): void => {};
    vi.spyOn(fake, 'setRelay').mockImplementation(() => new Promise((yes) => (answer = yes)));
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Settings' }));
    void tryRelay(new URL('https://my.example'), true);
    await fireEvent.click(await screen.findByRole('button', { name: 'Done' }));
    await fireEvent.click(screen.getByRole('button', { name: /^Mine/ }));
    await fireEvent.click(screen.getByRole('button', { name: 'Settings' }));
    answer();
    await vi.waitFor(() => expect(relay.said).toBe('relay.changed'));
    await fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    expect(screen.getByRole('button', { name: /^Mine/ })).toBeTruthy();
    void tryRelay(new URL('https://my.example'), true);
    await fireEvent.click(screen.getByRole('button', { name: /^Mine/ }));
    expect(screen.queryByText('123 456 789')).toBeNull();
    answer();
    expect(await screen.findByText('123 456 789')).toBeTruthy();
  });

  it('settings_of_the_menu_bar_open_over_the_first_page_and_not_over_a_code', async () => {
    const order = vi.spyOn(fake, 'takePendingSettings').mockResolvedValue(true);
    let asked = (): void => {};
    vi.spyOn(fake, 'onOpenSettings').mockImplementation(async (handler) => {
      asked = handler;
      return () => {};
    });
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Done' }));
    await fireEvent.click(screen.getByRole('button', { name: /^Mine/ }));
    const before = order.mock.calls.length;
    asked();
    await vi.waitFor(() => expect(order.mock.calls.length).toBe(before + 1));
    await tick();
    expect(screen.queryByRole('heading', { name: 'Settings' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Back' })).toBeTruthy();
  });
});
