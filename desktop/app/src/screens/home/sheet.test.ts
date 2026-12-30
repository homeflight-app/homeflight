import { describe, expect, it } from 'vitest';
import type { SendState, Transfer } from '../../lib/api/types';
import { time } from '../../lib/i18n/format';
import { sheet } from './sheet';

const sent = (state: SendState) =>
  ({
    direction: 'sent',
    peer: 'p',
    peerName: 'Ana',
    names: ['a.jpg'],
    state,
    phrase: { key: 'state.waiting_on', params: [['name', 'Ana']] },
    updated: 0,
    note: null,
  }) as unknown as Transfer;

const at = `Today, ${time(0)}`;

describe('the date of the sheet (13)', () => {
  it('a_failed_send_has_only_the_date_the_reason_goes_below', () => {
    const told = sheet(sent({ kind: 'failed', reason: 'other', time: 0 }), 'Today', false);
    expect(told.when).toBe(at);
    expect(told.note).toBeTruthy();
  });

  it('an_ended_one_says_how', () => {
    const when = (state: SendState) => sheet(sent(state), 'Today', false).when;
    expect(when({ kind: 'delivered', time: 0 })).toBe(`${at} · Delivered`);
    expect(when({ kind: 'cancelled', time: 0 })).toBe(`${at} · Cancelled`);
  });

  it('an_unfinished_one_says_its_sentence', () => {
    const state: SendState = { kind: 'waiting', reason: { kind: 'deviceOn' } };
    expect(sheet(sent(state), 'Today', false).when).toContain('Today · ');
  });
});
