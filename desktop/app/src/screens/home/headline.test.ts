import { describe, expect, it } from 'vitest';
import type { SendState, Transfer } from '../../lib/api/types';
import { headline } from './headline';

function sent(id: string, state: SendState): Transfer {
  return {
    id,
    direction: 'sent',
    peer: 'p',
    peerName: 'Study',
    names: ['a.jpg'],
    bytes: 1,
    state,
    phrase: { key: 'state.preparing.one', params: [] },
    updated: 0,
    folder: null,
    path: null,
    note: null,
    action: null,
  };
}

const sending: SendState = { kind: 'sending', percent: 40 };
const off: SendState = { kind: 'waiting', reason: { kind: 'deviceOn' } };
const failed: SendState = { kind: 'failed', reason: 'noSpace', time: 0 };
const done: SendState = { kind: 'delivered', time: 0 };

const say = (transfers: Transfer[], dismissed: string[] = [], online = true) =>
  headline(transfers, [], new Set(dismissed), online);

describe('headline', () => {
  it('a_failure_comes_before_a_send_under_way', () => {
    const result = say([sent('a', sending), sent('b', failed)]);
    expect([result.kind, result.transfer?.id]).toEqual(['failed', 'b']);
  });

  it('a_dismissed_failure_is_not_shown', () => {
    expect(say([sent('b', failed)], ['b']).kind).toBe('quiet');
  });

  it('two_unfinished_sends_are_many', () => {
    expect(say([sent('a', sending), sent('b', off)])).toMatchObject({ kind: 'going', count: 2 });
  });

  it('no_network_is_said_even_with_nothing_pending', () => {
    expect(say([sent('a', done)], [], false).kind).toBe('offline');
    expect(say([], [], false).kind).toBe('offline');
    expect(say([sent('a', off)], [], false).kind).toBe('offline');
  });

  it('held_by_a_guardian_is_waiting', () => {
    expect(say([sent('a', { kind: 'heldBy', guardian: 'x' })]).kind).toBe('waiting');
  });

  it('nothing_ever_sent_is_ready', () => {
    expect(say([]).kind).toBe('ready');
  });

  it('all_final_is_quiet', () => {
    expect(say([sent('a', done), sent('b', { kind: 'cancelled', time: 0 })]).kind).toBe('quiet');
  });
});
