// A link of an invitation that fails at once is tried again by itself, once.
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { PairFailure } from '../../lib/api/types';
import AddDestination from '../AddDestination.svelte';
import { held, left } from './doors';
import { scripted } from './engine.test-helper';

const LINK = 'https://homeflight.app/i#abc';
const WAITING = 'Waiting for the person who invited you';
const NO_ANSWER = 'The other device does not answer';

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  held.clear();
  left.clear();
});

const pass = (ms: number) => vi.advanceTimersByTimeAsync(ms);
const heading = (name: string) => screen.queryByRole('heading', { name });

async function open(value = LINK) {
  const engine = scripted();
  const onasked = vi.fn();
  render(AddDestination, { start: { page: 'paste' }, onasked });
  await fireEvent.input(screen.getByRole('textbox'), { target: { value } });
  await pass(0);
  return { ...engine, onasked };
}

it('a_link_that_fails_at_once_is_tried_again_once_with_no_error', async () => {
  const engine = await open();
  engine.fail('s1');
  await pass(1900);
  expect(heading(WAITING)).toBeTruthy();
  expect(engine.started).toHaveLength(1);
  expect([...held]).toEqual([]);
  await pass(200);
  expect(engine.started.map((x) => x.start)).toEqual(
    Array(2).fill({ kind: 'joinLink', link: LINK, scanned: false }),
  );
  expect([...held]).toEqual(['s2']);
  // The one before is nobody's.
  engine.emojis('s1');
  expect(engine.onasked).not.toHaveBeenCalled();
  engine.emojis('s2');
  expect(engine.onasked).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: 's2' }));
});

it('the_second_failure_is_said_and_try_again_has_its_own_second', async () => {
  const engine = await open();
  engine.pairStart.mockRejectedValueOnce({ code: 'io' });
  engine.fail('s1', 'timeout');
  await pass(2100);
  expect(heading(NO_ANSWER)).toBeTruthy();
  await pass(20_000);
  expect(engine.pairStart).toHaveBeenCalledTimes(2);
  await fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
  // Now the call itself fails.
  engine.pairStart.mockRejectedValueOnce({ code: 'io' });
  await fireEvent.input(screen.getByRole('textbox'), { target: { value: LINK } });
  await pass(2100);
  expect(heading(WAITING)).toBeTruthy();
  expect(engine.pairStart).toHaveBeenCalledTimes(4);
});

it('used_at_the_second_says_what_went_wrong_at_the_first', async () => {
  const engine = await open();
  engine.fail('s1', 'timeout');
  await pass(2100);
  engine.fail('s2', 'used');
  await pass(0);
  expect(heading(NO_ANSWER)).toBeTruthy();
});

it('what_is_final_late_or_of_numbers_is_not_tried_again', async () => {
  for (const reason of ['used', 'expired', 'refused', 'notFromCamera'] as PairFailure[]) {
    const engine = await open();
    engine.fail('s1', reason);
    await pass(5000);
    expect(engine.started, reason).toHaveLength(1);
    expect(heading(WAITING)).toBeNull();
    cleanup();
  }
  const late = await open();
  await pass(10_000);
  late.fail('s1', 'timeout');
  await pass(5000);
  expect(late.started).toHaveLength(1);
  cleanup();
  const numbers = await open('123456789');
  numbers.fail('s1');
  await pass(5000);
  expect(numbers.started).toHaveLength(1);
});

it('who_cancels_meanwhile_leaves_nothing_alive', async () => {
  const engine = await open();
  engine.fail('s1');
  await pass(1000);
  await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  await pass(5000);
  expect(engine.started).toHaveLength(1);
  expect([...held]).toEqual([]);
  expect(vi.getTimerCount()).toBe(0);
});
