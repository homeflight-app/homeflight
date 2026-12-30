import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../App.svelte';
import { api } from '../lib/api';
import { stores } from '../lib/stores.svelte';
import AddDestination from './AddDestination.svelte';

afterEach(async () => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  for (const open of await api.invitations()) await api.pairCancel(open.id);
  stores.invitations = [];
  localStorage.clear();
});

const click = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }));
const copy = () => screen.findByRole('button', { name: 'Copy link' });
const clipboard = () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal('navigator', { onLine: true, language: 'en', clipboard: { writeText } });
  return writeText;
};

async function toWay() {
  await click(/^Someone else’s/);
  const name = await screen.findByRole('textbox', { name: 'Name of their device' });
  await fireEvent.input(name, { target: { value: ' Ana ' } });
  await click('Continue');
}

describe('inviting', () => {
  it('asks_for_the_name_first_and_says_no_price', async () => {
    const start = vi.spyOn(api, 'pairStart');
    render(AddDestination);
    await click(/^Someone else’s/);
    const name = await screen.findByRole('textbox', { name: 'Name of their device' });
    expect(document.activeElement).toBe(name);
    expect(name.getAttribute('placeholder')).toBe('Ana’s phone');
    const next = screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement;
    await fireEvent.input(name, { target: { value: '   ' } });
    expect(next.disabled).toBe(true);
    await fireEvent.submit(document.querySelector('form')!);
    await fireEvent.input(name, { target: { value: 'Ana' } });
    await click('Continue');
    expect(screen.getByRole('heading', { name: 'How do you add it?' })).toBeTruthy();
    expect(document.body.textContent).not.toMatch(/€|4\.99/);
    expect(start).not.toHaveBeenCalled();
  });

  it('the_link_is_copied_and_then_home_says_it_waits', async () => {
    const writeText = clipboard();
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Add' }));
    await toWay();
    await click(/Send a link/);
    await fireEvent.click(await copy());
    expect(writeText).toHaveBeenCalledWith(
      expect.stringContaining('https://homeflight.app/i#fake'),
    );
    expect(await screen.findByRole('button', { name: 'Copy it again' })).toBeTruthy();
    await click('Done');
    expect(
      await screen.findByRole('heading', {
        name: 'Waiting for the invitation for Ana to be opened',
      }),
    ).toBeTruthy();
    expect(await api.invitations()).toHaveLength(1);
  });

  it('back_before_copying_leaves_no_invitation', async () => {
    render(AddDestination);
    await toWay();
    await click(/Send a link/);
    await copy();
    await click('Back');
    await vi.waitFor(async () => expect(await api.invitations()).toEqual([]));
  });

  it('a_page_left_before_copying_leaves_no_invitation', async () => {
    const { unmount } = render(AddDestination);
    await toWay();
    await click(/Send a link/);
    await copy();
    // As when a question of another pairing takes its place.
    unmount();
    await vi.waitFor(async () => expect(await api.invitations()).toEqual([]));
  });

  it('a_link_selected_by_hand_is_not_cancelled_by_back', async () => {
    vi.stubGlobal('navigator', { onLine: true, language: 'en' });
    render(AddDestination);
    await toWay();
    await click(/Send a link/);
    await fireEvent.click(await copy());
    await click('Back');
    expect(await api.invitations()).toHaveLength(1);
  });

  it('the_message_copied_by_hand_counts_as_copied', async () => {
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Add' }));
    await toWay();
    await click(/Send a link/);
    await copy();
    const message = screen.getByText(/https:\/\/homeflight\.app\/i#fake/);
    // A word of it is not the invitation.
    const range = document.createRange();
    range.setStart(message.firstChild!, 0);
    range.setEnd(message.firstChild!, 3);
    getSelection()?.removeAllRanges();
    getSelection()?.addRange(range);
    const setData = vi.fn();
    await fireEvent.copy(message, { clipboardData: { setData } });
    expect(setData).not.toHaveBeenCalled();
    expect(screen.queryByRole('button', { name: 'Done' })).toBeNull();
    getSelection()?.selectAllChildren(message);
    await fireEvent.copy(message, { clipboardData: { setData } });
    expect(setData).toHaveBeenCalledWith('text/plain', message.textContent);
    expect(await screen.findByRole('button', { name: 'Done' })).toBeTruthy();
    // Back is not another way to make a second one.
    await click('Back');
    expect(
      await screen.findByRole('heading', {
        name: 'Waiting for the invitation for Ana to be opened',
      }),
    ).toBeTruthy();
    expect(await api.invitations()).toHaveLength(1);
  });

  it('a_link_opened_asks_with_the_persons_name', async () => {
    clipboard();
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Add' }));
    await toWay();
    await click(/Send a link/);
    await fireEvent.click(await copy());
    await click('Done');
    const [open] = await api.invitations();
    window.__fake!.opened(open!.id);
    expect(
      await screen.findByRole('heading', { name: 'Does Ana show these pictures?' }),
    ).toBeTruthy();
    expect(screen.getByText('Look at both screens together, or call each other.')).toBeTruthy();
    await click('No');
  });

  it('a_code_shown_here_is_never_on_home', async () => {
    render(AddDestination);
    await toWay();
    await click(/Give them a code/);
    expect(await screen.findByRole('img', { name: 'Code for Ana' })).toBeTruthy();
    expect(await api.invitations()).toEqual([]);
  });

  it('a_link_made_before_is_copied_again', async () => {
    const start = vi.spyOn(api, 'pairStart');
    const writeText = clipboard();
    const link = 'https://homeflight.app/i#old';
    render(AddDestination, { start: { page: 'copy', name: 'Ana', link } });
    expect(screen.queryByText('The link works for 24 hours.')).toBeNull();
    await click('Copy link');
    expect(writeText).toHaveBeenCalledWith(expect.stringContaining(link));
    expect(start).not.toHaveBeenCalled();
  });
});
