import { afterEach, expect, it, vi } from 'vitest';
import { deaf, DEAF_MS } from './deaf';

afterEach(() => vi.useRealTimers());

it('buttons_that_come_by_themselves_are_deaf_for_a_moment', () => {
  vi.useFakeTimers();
  const node = document.createElement('div');
  deaf(node);
  vi.advanceTimersByTime(DEAF_MS - 1);
  expect(node.inert).toBe(true);
  vi.advanceTimersByTime(1);
  expect(node.inert).toBe(false);
});

it('buttons_that_stay_hear_again_when_it_ends_before', () => {
  vi.useFakeTimers();
  const node = document.createElement('div');
  deaf(node)();
  expect(node.inert).toBe(false);
});
