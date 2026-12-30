// A held send and its window: blocked, or closed meanwhile, it is said and nothing leaves later.
import { afterEach, beforeEach, expect, it, vi, type Mock, type MockInstance } from 'vitest';
import { api } from './api';
import type { Destination, Forecast, NoteInput } from './api/types';
import { forget, send, sending, undoHold } from './sending.svelte';

type Close = (event: { preventDefault: () => void }) => void;

const shell = vi.hoisted(() => ({
  /** The listeners there are: each one stops by itself, as Tauri's do. */
  close: new Set<(event: { preventDefault: () => void }) => void>(),
  hide: vi.fn(async () => {}),
  destroy: vi.fn(async () => {}),
  visible: false,
}));
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    hide: shell.hide,
    destroy: shell.destroy,
    isVisible: async () => shell.visible,
    onCloseRequested: async (handler: Close) => {
      shell.close.add(handler);
      return () => shell.close.delete(handler);
    },
  }),
}));

const ANA: Destination = {
  id: 'ana',
  kind: 'person',
  name: 'Ana',
  folder: null,
  platform: 6,
  lastUsed: 1,
};
const NOTE: NoteInput = { kind: 'text', text: 'hello' };
const BLOCKED: Forecast = { blocked: true, phrases: [{ key: 'send.unreadable', params: [] }] };

let sendNote: MockInstance<typeof api.sendNote>;
let told: Mock<NonNullable<typeof api.notifyFailure>>;

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal('__TAURI_INTERNALS__', {});
  shell.hide.mockClear();
  shell.destroy.mockClear();
  shell.visible = false;
  sendNote = vi.spyOn(api, 'sendNote').mockResolvedValue('t1');
  told = vi.fn<NonNullable<typeof api.notifyFailure>>(async () => {});
  api.notifyFailure = told;
});

afterEach(async () => {
  undoHold();
  await vi.runAllTimersAsync();
  forget();
  Object.assign(sending, { message: null, choose: null });
  localStorage.clear();
  delete api.notifyFailure;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

/** The user closes the window; whether the app kept it from closing. */
async function close(): Promise<boolean> {
  await vi.advanceTimersByTimeAsync(0);
  const preventDefault = vi.fn();
  shell.close.forEach((handler) => handler({ preventDefault }));
  return preventDefault.mock.calls.length > 0;
}

/** A forecast that answers when the test says. */
function later(): (forecast: Forecast) => void {
  let answer: (forecast: Forecast) => void = () => {};
  vi.spyOn(api, 'forecast').mockImplementation(() => new Promise((done) => (answer = done)));
  return (forecast) => answer(forecast);
}

it('a_held_send_that_is_blocked_says_why_and_never_leaves', async () => {
  vi.spyOn(api, 'forecast').mockResolvedValue(BLOCKED);
  await send(ANA, { note: NOTE });
  await vi.advanceTimersByTimeAsync(0);
  expect(sending.message).toMatch(/cannot be read/);
  expect(sending.held).toBeNull();
  await vi.advanceTimersByTimeAsync(60_000);
  expect(sendNote).not.toHaveBeenCalled();
  expect(localStorage.getItem('hf.holding')).toBeNull();
  // The window is free to close again, and needs no notice: it shows the sentence.
  expect(shell.close.size).toBe(0);
  expect(told).not.toHaveBeenCalled();
});

it('closing_the_window_while_a_send_is_held_hides_it_and_a_block_is_notified', async () => {
  const answer = later();
  await send(ANA, { note: NOTE });
  expect(await close()).toBe(true);
  expect(shell.hide).toHaveBeenCalledOnce();
  answer(BLOCKED);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(told).toHaveBeenCalledExactlyOnceWith(expect.stringMatching(/cannot be read/));
  expect(sendNote).not.toHaveBeenCalled();
});

it('a_send_that_fails_with_the_window_closed_is_notified', async () => {
  sendNote.mockRejectedValue({ code: 'io' });
  await send(ANA, { note: NOTE });
  await close();
  await vi.advanceTimersByTimeAsync(4000);
  expect(told).toHaveBeenCalledExactlyOnceWith(expect.stringMatching(/Ana/));
  await vi.advanceTimersByTimeAsync(60_000);
  expect(sendNote).toHaveBeenCalledOnce();
});

it('the_window_stays_marked_closed_while_the_send_before_is_still_leaving', async () => {
  let taken: (id: string) => void = () => {};
  sendNote.mockImplementationOnce(() => new Promise((done) => (taken = done)));
  await send(ANA, { note: NOTE });
  await vi.advanceTimersByTimeAsync(10);
  const answer = later();
  // A second one while the first is on its way to the engine.
  await send(ANA, { note: { kind: 'text', text: 'again' } });
  await close();
  taken('t1');
  await vi.advanceTimersByTimeAsync(0);
  answer(BLOCKED);
  await vi.advanceTimersByTimeAsync(0);
  expect(told).toHaveBeenCalledOnce();
});

it('an_undone_send_frees_the_window_and_never_leaves', async () => {
  await send(ANA, { note: NOTE });
  await vi.advanceTimersByTimeAsync(0);
  undoHold();
  await vi.advanceTimersByTimeAsync(60_000);
  expect(shell.close.size).toBe(0);
  expect(sendNote).not.toHaveBeenCalled();
});

it('a_send_held_after_an_undone_one_has_its_own_four_seconds', async () => {
  await send(ANA, { note: NOTE });
  await vi.advanceTimersByTimeAsync(3000);
  undoHold();
  await send(ANA, { note: NOTE });
  await vi.advanceTimersByTimeAsync(3999);
  expect(sendNote).not.toHaveBeenCalled();
});

it('the_window_closed_over_a_hold_is_destroyed_once_it_has_left', async () => {
  vi.spyOn(api, 'forecast').mockResolvedValue({ blocked: false, phrases: [] });
  let left = (): void => {};
  sendNote.mockImplementation(() => new Promise((done) => (left = () => done('t1'))));
  await send(ANA, { note: NOTE });
  expect(await close()).toBe(true);
  await vi.advanceTimersByTimeAsync(4000);
  expect(shell.destroy).not.toHaveBeenCalled();
  left();
  await vi.advanceTimersByTimeAsync(0);
  expect(shell.destroy).toHaveBeenCalledOnce();
});

it('a_window_shown_again_or_never_closed_stays', async () => {
  vi.spyOn(api, 'forecast').mockResolvedValue({ blocked: false, phrases: [] });
  await send(ANA, { note: NOTE });
  await vi.advanceTimersByTimeAsync(4000);
  await send(ANA, { note: NOTE });
  await close();
  shell.visible = true;
  await vi.advanceTimersByTimeAsync(4000);
  expect(shell.destroy).not.toHaveBeenCalled();
});

it('a_hold_blocked_behind_a_closed_window_destroys_it_after_the_notice', async () => {
  const answer = later();
  await send(ANA, { note: NOTE });
  await close();
  answer(BLOCKED);
  await vi.advanceTimersByTimeAsync(0);
  expect(told).toHaveBeenCalledOnce();
  expect(shell.destroy).toHaveBeenCalledOnce();
});
