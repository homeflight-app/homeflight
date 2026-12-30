import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../../App.svelte';
import { api } from '../../lib/api';
import AddDestination from '../AddDestination.svelte';
import { scripted } from './engine.test-helper';
import { RENEW_MS } from './twoDoors.svelte';

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const click = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }));
const heading = (name: string | RegExp) => screen.queryByRole('heading', { name });
const settle = async () => {
  for (let i = 0; i < 5; i += 1) await Promise.resolve();
  await tick();
};

/** A computer of my own added from "Add", up to its code and numbers. */
async function show(props: Parameters<typeof render<typeof AddDestination>>[1] = {}) {
  const engine = scripted();
  render(AddDestination, { start: { page: 'show' }, ...(props as object) });
  await settle();
  return engine;
}

describe('the code and the numbers', () => {
  it('are_two_pairings_on_one_page', async () => {
    const engine = await show();
    expect(engine.started.map((s) => s.start.kind)).toEqual(['inviteOwnQr', 'inviteOwnCode']);
    engine.say('s2', { kind: 'showCode', code: '472918305' });
    await tick();
    expect(screen.getByText('472 918 305')).toBeTruthy();
  });

  it('the_first_pictures_win_and_the_other_is_cancelled_only_then', async () => {
    const onasked = vi.fn();
    const engine = await show({ onasked } as never);
    engine.say('s1', { kind: 'showLink', link: 'https://homeflight.app/i#a' });
    engine.say('s2', { kind: 'showCode', code: '472918305' });
    expect(engine.cancel).not.toHaveBeenCalled();
    engine.emojis('s2');
    expect(engine.cancel).toHaveBeenCalledExactlyOnceWith('s1');
    engine.emojis('s1');
    expect(onasked).toHaveBeenCalledOnce();
    expect(onasked.mock.calls[0]![0]).toMatchObject({ id: 's2', theyScanned: false });
    expect(engine.confirm).not.toHaveBeenCalled();
  });

  it('one_door_failing_leaves_the_page', async () => {
    const engine = await show();
    engine.say('s2', { kind: 'showCode', code: '111111111' });
    engine.fail('s1');
    await settle();
    expect(heading('Point the other device at this code')).toBeTruthy();
    expect(screen.getByText('111 111 111')).toBeTruthy();
  });

  it('a_drawing_that_fails_is_opened_again_under_the_same_three', async () => {
    const engine = await show();
    engine.say('s2', { kind: 'showCode', code: '111111111' });
    for (let i = 0; i < 4; i += 1) {
      expect(document.querySelector('.qr')).toBeTruthy();
      engine.fail(engine.last('inviteOwnQr'));
      await settle();
    }
    expect(engine.started.filter((s) => s.start.kind === 'inviteOwnQr')).toHaveLength(4);
    expect(document.querySelector('.qr')).toBeNull();
    expect(screen.getByText('111 111 111')).toBeTruthy();
    expect(engine.cancel).not.toHaveBeenCalled();
  });

  it('new_numbers_at_most_three_times_then_the_drawing_is_alone', async () => {
    const engine = await show();
    for (let i = 0; i < 4; i += 1) {
      engine.fail(engine.last('inviteOwnCode'));
      await settle();
    }
    const numbers = engine.started.filter((s) => s.start.kind === 'inviteOwnCode');
    expect(numbers).toHaveLength(4);
    expect(screen.queryByText('Or type these numbers there')).toBeNull();
    expect(heading('Point the other device at this code')).toBeTruthy();
    engine.fail('s1');
    await settle();
    expect(heading('It did not work')).toBeTruthy();
    await click('Try again');
    await settle();
    expect(heading('Point the other device at this code')).toBeTruthy();
  });

  it('is_renewed_twice_by_its_own_timer_then_asks_for_a_tap', async () => {
    vi.useFakeTimers();
    const engine = await show();
    for (let i = 0; i < 4; i += 1) {
      engine.fail(engine.last('inviteOwnCode'));
      await settle();
    }
    await vi.advanceTimersByTimeAsync(RENEW_MS);
    // The count of new numbers is not begun again.
    expect(engine.started.filter((s) => s.start.kind === 'inviteOwnCode')).toHaveLength(4);
    expect(engine.cancel).toHaveBeenCalledWith('s1');
    await vi.advanceTimersByTimeAsync(RENEW_MS);
    expect(engine.started.filter((s) => s.start.kind === 'inviteOwnQr')).toHaveLength(3);
    await vi.advanceTimersByTimeAsync(RENEW_MS);
    expect(engine.started.filter((s) => s.start.kind === 'inviteOwnQr')).toHaveLength(3);
    expect(heading('That code no longer works')).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Try again' })).toBeTruthy();
  });

  it('leaving_the_page_ends_both', async () => {
    const engine = scripted();
    const view = render(AddDestination, { start: { page: 'here', name: 'Ana' } });
    await settle();
    expect(engine.started.map((s) => s.start)).toMatchObject([
      { kind: 'invitePerson', by: 'qr', nameHint: 'Ana' },
      { kind: 'invitePerson', by: 'code', nameHint: 'Ana' },
    ]);
    view.unmount();
    expect(engine.cancel.mock.calls.map((c) => c[0])).toEqual(['s1', 's2']);
  });

  it('one_door_without_the_server_is_opened_again_and_an_empty_page_says_it_connects', async () => {
    vi.useFakeTimers();
    const engine = scripted();
    engine.pairStart.mockRejectedValueOnce({ code: 'offline' });
    render(AddDestination, { start: { page: 'show' } });
    await settle();
    expect(screen.getByRole('status').textContent).toBe('Connecting…');
    expect(engine.started).toHaveLength(1);
    vi.advanceTimersByTime(5000);
    await settle();
    expect(engine.started.map((s) => s.start.kind)).toEqual(['inviteOwnCode', 'inviteOwnQr']);
    engine.say('s1', { kind: 'showCode', code: '111111111' });
    await settle();
    expect(screen.queryByRole('status')).toBeNull();
  });

  it('without_a_network_it_says_so', async () => {
    vi.spyOn(navigator, 'onLine', 'get').mockReturnValue(false);
    const engine = await show();
    expect(heading('No connection')).toBeTruthy();
    expect(engine.pairStart).not.toHaveBeenCalled();
  });
});

describe('typing and pasting', () => {
  const type = (value: string, inputType = 'insertText') =>
    fireEvent.input(screen.getByRole('textbox'), { target: { value }, inputType });

  it('nine_digits_join_and_wrong_ones_are_asked_again', async () => {
    const engine = scripted();
    render(AddDestination, { start: { page: 'nums' } });
    const live = document.querySelector('[aria-live]');
    await type('47291830a5');
    await settle();
    expect(engine.started[0]!.start).toEqual({ kind: 'joinCode', code: '472918305' });
    expect(heading('Connecting…')).toBeTruthy();
    engine.fail('s1', 'timeout');
    await settle();
    // Seen, and said by a part of the page that was there before it.
    expect(document.querySelector('.error')?.textContent).toMatch(
      /It did not work\. Type the numbers/,
    );
    expect(live!.isConnected && live!.textContent).toMatch(/It did not work\. Type the numbers/);
    expect((screen.getByRole('textbox') as HTMLInputElement).value).toBe('');
  });

  it('a_pasted_link_goes_on_and_anything_else_is_said', async () => {
    const engine = scripted();
    render(AddDestination, { start: { page: 'paste' } });
    await type('https://homeflight.app/x', 'insertText');
    expect(screen.queryByText('That is not a Homeflight code')).toBeNull();
    await type('https://example.org/i#abc', 'insertFromPaste');
    expect(screen.getAllByText('That is not a Homeflight code')).toHaveLength(2);
    expect((screen.getByRole('textbox') as HTMLInputElement).value).toBe('');
    await type('Join me: https://homeflight.app/i#abc_-1', 'insertFromPaste');
    await settle();
    const link = 'https://homeflight.app/i#abc_-1';
    expect(engine.started[0]!.start).toEqual({ kind: 'joinLink', link, scanned: false });
    expect(heading('Waiting for the person who invited you')).toBeTruthy();
    await click('Cancel');
    expect(engine.cancel).toHaveBeenCalledWith('s1');
  });

  it('numbers_of_who_invited_are_a_persons', async () => {
    const engine = scripted();
    render(AddDestination, { start: { page: 'paste' } });
    await type('123 456 789');
    await settle();
    expect(engine.started[0]!.start).toEqual({ kind: 'joinPersonCode', code: '123456789' });
    engine.fail('s1', 'used');
    await settle();
    expect(heading('That code no longer works')).toBeTruthy();
    await click('Try again');
    expect(heading('Paste the link or type the numbers')).toBeTruthy();
  });
});

describe('who was invited and used a code of their own device', () => {
  const own = 'This code adds a device of yours, not another person’s.';

  async function paste(person: boolean) {
    const engine = scripted();
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Add' }));
    await click(/I have been invited/);
    const value = 'https://homeflight.app/i#abc';
    await fireEvent.input(screen.getByRole('textbox'), { target: { value } });
    await settle();
    engine.emojis('s1', person);
    await settle();
    return engine;
  }

  it('is_told_before_any_yes', async () => {
    const engine = await paste(false);
    expect(screen.getByText(own)).toBeTruthy();
    expect(screen.queryByText(/Look at both screens/)).toBeNull();
    expect(engine.confirm).not.toHaveBeenCalled();
    await click('No');
  });

  it('is_not_told_of_a_person', async () => {
    await paste(true);
    expect(screen.queryByText(own)).toBeNull();
    expect(screen.getByText(/Look at both screens/)).toBeTruthy();
    await click('No');
  });
});

describe('the four pictures in the app', () => {
  async function open(engine: ReturnType<typeof scripted>) {
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Add' }));
    await click(/^Mine/);
    await click('A computer');
    await click('Show a code here');
    await settle();
    return engine;
  }

  it('yes_answers_the_pictures_on_screen_and_the_page_changes_at_once', async () => {
    const engine = await open(scripted());
    // The engine never answers: the page changes all the same.
    engine.confirm.mockReturnValue(new Promise<void>(() => {}));
    engine.emojis('s2');
    await settle();
    engine.emojis('s1', true);
    await settle();
    expect(heading('Does peer of s2 show these pictures?')).toBeTruthy();
    expect(engine.confirm).not.toHaveBeenCalled();
    await click('Yes, the same');
    expect(engine.confirm).toHaveBeenCalledExactlyOnceWith('s2', true);
    expect(heading('Waiting for peer of s2 to answer')).toBeTruthy();
    expect(screen.queryByRole('button', { name: /Yes|No|Cancel/ })).toBeNull();
    engine.cancel.mockClear();
    await click('Close');
    await settle();
    expect(engine.cancel).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog')).toBeNull();
    // It comes late: Home says it.
    engine.say('s2', { kind: 'paired', name: 'Study PC' });
    await settle();
    expect(screen.getByText(/You can now send to Study PC/)).toBeTruthy();
  });

  it('a_second_question_waits_its_turn_unless_its_pairing_fails', async () => {
    const engine = await open(scripted());
    engine.emojis('s1');
    await settle();
    engine.emojis('broken', true);
    engine.emojis('late', true);
    engine.fail('broken');
    await settle();
    expect(heading('Does peer of s1 show these pictures?')).toBeTruthy();
    await click('No');
    await settle();
    expect(heading('Does peer of late show these pictures?')).toBeTruthy();
    expect(engine.confirm).toHaveBeenCalledExactlyOnceWith('s1', false);
    await click('Yes, the same');
    expect(engine.confirm).toHaveBeenLastCalledWith('late', true);
  });

  it('after_the_drawing_there_is_nothing_to_wait_for_from_them', async () => {
    const engine = await open(scripted());
    engine.emojis('s1');
    await settle();
    await click('Yes, the same');
    expect(heading('One moment…')).toBeTruthy();
    engine.fail('s1', 'refused');
    await settle();
    expect(heading('They have not been joined')).toBeTruthy();
    await click('Try again');
    await settle();
    expect(heading('Point the other device at this code')).toBeTruthy();
  });

  it('a_person_who_read_the_drawing_has_not_said_yes_yet', async () => {
    const engine = scripted();
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Add' }));
    await click(/^Someone else’s/);
    const name = await screen.findByRole('textbox', { name: 'Name of their device' });
    await fireEvent.input(name, { target: { value: 'Ana' } });
    await click('Continue');
    await click(/Give them a code/);
    await settle();
    engine.emojis('s1', true);
    await settle();
    await click('Yes, the same');
    expect(heading('One moment…')).toBeNull();
    expect(heading(/Ana/)).toBeTruthy();
  });

  it('no_goes_home', async () => {
    const engine = await open(scripted());
    engine.emojis('s1');
    await settle();
    await click('No');
    await settle();
    expect(engine.confirm).toHaveBeenCalledWith('s1', false);
    expect(screen.queryByRole('dialog')).toBeNull();
  });
});

describe('invitations', () => {
  it('the_question_names_who_was_invited_not_their_device', async () => {
    const ana = {
      id: 'link-of-ana',
      nameHint: 'Ana',
      link: 'https://homeflight.app/i#x',
      expires: 0,
    };
    vi.spyOn(api, 'invitations').mockResolvedValue([ana]);
    const engine = scripted();
    render(App);
    await screen.findByRole('button', { name: 'Add' });
    engine.emojis('link-of-ana', true);
    await settle();
    expect(heading('Does Ana show these pictures?')).toBeTruthy();
    await click('Yes, the same');
    engine.say('link-of-ana', { kind: 'paired', name: 'Study PC' });
    await settle();
    expect(screen.getByText(/You can now send to Ana/)).toBeTruthy();
  });

  it('eight_unopened_are_said_at_the_first_tap', async () => {
    const eight = Array.from({ length: 8 }, (_, i) => ({
      id: `i${i}`,
      nameHint: 'x',
      link: 'https://homeflight.app/i#x',
      expires: 0,
    }));
    vi.spyOn(api, 'invitations').mockResolvedValue(eight);
    render(AddDestination);
    await click(/^Someone else’s/);
    await settle();
    expect(heading('8 invitations are still unopened')).toBeTruthy();
    await click('Close');
    await click(/I have been invited/);
    expect(heading('Paste the link or type the numbers')).toBeTruthy();
  });

  it('the_words_quoted_for_the_other_device_are_the_buttons_it_shows', () => {
    const files = import.meta.glob<Record<string, string>>('$i18n/*.json', {
      eager: true,
      import: 'default',
    });
    expect(Object.keys(files)).toHaveLength(7);
    for (const [file, t] of Object.entries(files)) {
      expect(t['add.other_open'], file).toContain(t['home.add']!);
      expect(t['add.other_open'], file).toContain(t['add.whose_mine']!);
      expect(t['invite.here_text'], file).toContain(t['invite.them']!);
    }
  });
});

describe('what App and Home hand over', () => {
  const ana = { id: 'i1', nameHint: 'Ana', link: 'https://homeflight.app/i#x', expires: 0 };

  it('invite_again_opens_the_ways_with_the_name', async () => {
    render(AddDestination, { start: { page: 'way', name: 'Ana' } });
    await settle();
    expect(heading('How do you add it?')).toBeTruthy();
  });

  it('invite_again_says_the_limit_too', async () => {
    vi.spyOn(api, 'invitations').mockResolvedValue(Array.from({ length: 8 }, () => ana));
    render(AddDestination, { start: { page: 'way', name: 'Ana' } });
    await settle();
    expect(heading('8 invitations are still unopened')).toBeTruthy();
  });
});
