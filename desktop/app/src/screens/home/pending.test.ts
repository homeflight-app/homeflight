import { describe, expect, it } from 'vitest';
import type { Invitation, SendState, Transfer } from '../../lib/api/types';
import { listed, pending, shownRows } from './pending';

function sent(id: string, state: SendState): Transfer {
  return { id, direction: 'sent', state, updated: 1 } as Transfer;
}

const ask = (id: string, updated: number) =>
  ({
    id,
    direction: 'received',
    state: { kind: 'waiting', reason: { kind: 'accept' } },
    updated,
  }) as Transfer;

const invitation = (id: string): Invitation => ({ id, nameHint: id, link: 'l', expires: 9 });

const none = { invitations: [], expired: [], dismissed: new Set<string>(), answered: [] };

describe('what is pending', () => {
  it('comes_in_order_asks_failed_going_invitations', () => {
    const list = pending({
      ...none,
      transfers: [
        sent('going', { kind: 'sending', percent: 1 }),
        sent('bad', { kind: 'failed', reason: 'other', time: 1 }),
        sent('need', { kind: 'needsYou' }),
        ask('late', 5),
        ask('early', 2),
        sent('done', { kind: 'delivered', time: 1 }),
      ],
      invitations: [invitation('inv')],
      expired: [invitation('old')],
    });
    expect(list.map((item) => item.id)).toEqual([
      'early',
      'late',
      'need',
      'bad',
      'old',
      'going',
      'inv',
    ]);
  });

  it('leaves_out_what_was_dismissed_or_answered', () => {
    const list = pending({
      ...none,
      transfers: [sent('bad', { kind: 'expired', time: 1 }), ask('a', 1)],
      dismissed: new Set(['bad']),
      answered: ['a'],
    });
    expect(list).toEqual([]);
  });

  it('an_expired_invitation_is_one_row_even_while_the_engine_still_lists_it', () => {
    const list = pending({
      ...none,
      transfers: [],
      invitations: [invitation('x')],
      expired: [invitation('x')],
    });
    expect(list.map((item) => item.kind)).toEqual(['expired']);
  });

  it('shows_four_rows_and_from_five_three', () => {
    const many = (n: number) =>
      pending({
        ...none,
        transfers: [],
        invitations: [...Array(n).keys()].map(String).map(invitation),
      });
    expect(shownRows(many(4), false)).toHaveLength(4);
    expect(shownRows(many(5), false)).toHaveLength(3);
    expect(shownRows(many(5), true)).toHaveLength(5);
  });

  it('lists_under_home_only_what_is_not_above', () => {
    const transfers = [sent('a', { kind: 'preparing' }), sent('b', { kind: 'preparing' })];
    expect(listed(transfers, pending({ ...none, transfers }))).toEqual([]);
    const one = [transfers[0]!];
    expect(listed(one, [], one[0])).toEqual([]);
    expect(listed(one, [])).toEqual(one);
  });
});
