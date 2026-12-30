import { describe, expect, it } from 'vitest';
import type { SendState } from '../api/types';
import { angle, baseline, kind, onwards, point, progress } from './flight';

describe('flight', () => {
  it('the_point_at_0_and_1_are_the_ends', () => {
    expect(point(0)).toEqual({ x: 16, y: 50 });
    expect(point(1)).toEqual({ x: 304, y: 50 });
  });

  it('the_point_at_half_is_160_22', () => {
    expect(point(0.5)).toEqual({ x: 160, y: 22 });
  });

  it('the_angle_is_minus_21_at_0_and_plus_21_at_1', () => {
    expect(angle(0)).toBeCloseTo(-21.25, 1);
    expect(angle(0.5)).toBe(0);
    expect(angle(1)).toBeCloseTo(21.25, 1);
  });

  it('sending_40_percent_is_t_0_412', () => {
    expect(progress({ kind: 'sending', percent: 40 })).toBeCloseTo(0.412, 10);
  });

  it('preparing_is_0_06', () => {
    expect(progress({ kind: 'preparing' })).toBe(0.06);
    expect(kind({ kind: 'preparing' })).toBe('go');
  });

  it('waiting_states_are_wait_at_0_3', () => {
    const states: SendState[] = [
      { kind: 'heldBy', guardian: 'Study' },
      { kind: 'waiting', reason: { kind: 'deviceOn' } },
      { kind: 'needsYou' },
    ];
    expect(states.map(kind)).toEqual(['wait', 'wait', 'needs']);
    for (const state of states) expect(progress(state)).toBe(0.3);
  });

  it('failed_expired_declined_are_fail', () => {
    const states: SendState[] = [
      { kind: 'failed', reason: 'noSpace', time: 0 },
      { kind: 'expired', time: 0 },
      { kind: 'declined', time: 0 },
    ];
    for (const state of states) expect([kind(state), progress(state)]).toEqual(['fail', 0.52]);
  });

  it('delivered_is_done_at_1', () => {
    const state: SendState = { kind: 'delivered', time: 0 };
    expect([kind(state), progress(state)]).toEqual(['done', 1]);
  });

  /** The places of one flight, from its start. */
  function flown(states: SendState[], offline = false): number[] {
    let last = 0.06;
    return states.map((state) => (last = onwards(state, last, offline)));
  }

  it('the_bird_never_goes_back', () => {
    const places = flown([
      { kind: 'preparing' },
      { kind: 'sending', percent: 40 },
      { kind: 'sending', percent: 100 },
      { kind: 'waiting', reason: { kind: 'confirmation' } },
      { kind: 'retrying' },
      { kind: 'sending', percent: 0 },
      { kind: 'delivered', time: 0 },
    ]);
    expect(places).toEqual([...places].sort((a, b) => a - b));
    expect(places[3]).toBeCloseTo(0.94, 10);
    expect(places[6]).toBe(1);
  });

  it('a_network_that_is_lost_does_not_take_the_bird_back', () => {
    expect(flown([{ kind: 'preparing' }], true)).toEqual([0.17]);
    expect(onwards({ kind: 'sending', percent: 40 }, 0.412, true)).toBe(0.412);
  });

  it('a_failure_has_its_own_place', () => {
    expect(onwards({ kind: 'expired', time: 0 }, 0.94)).toBe(0.52);
    expect(onwards({ kind: 'expired', time: 0 }, 0.94, true)).toBe(0.52);
  });

  it('a_longer_line_is_taller_up_to_a_limit', () => {
    expect([baseline(320), baseline(353), baseline(453), baseline(2000)]).toEqual([50, 50, 54, 72]);
    expect(point(1, 453)).toEqual({ x: 437, y: 54 });
  });
});
