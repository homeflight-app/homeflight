import { cleanup, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it } from 'vitest';
import type { Transfer } from '../../lib/api/types';
import { groupTitle } from './pending';
import Sentence from './Sentence.svelte';

afterEach(cleanup);

it('two_sends_under_way_are_said_in_words', () => {
  const transfer: Transfer = {
    id: 'a',
    direction: 'sent',
    peer: 'p',
    peerName: 'Study',
    names: ['a.jpg'],
    bytes: 1,
    state: { kind: 'sending', percent: 40 },
    phrase: { key: 'state.sending', params: [] },
    updated: 0,
    folder: null,
    path: null,
    note: null,
    action: null,
  };
  render(Sentence, {
    head: { kind: 'going', transfer, count: 2 },
    group: groupTitle(
      [transfer, { ...transfer, id: 'b' }].map((x) => ({ kind: 'open', id: x.id, transfer: x })),
      true,
    ),
    dragging: false,
    paired: null,
    ondismiss: () => {},
  });
  expect(screen.getAllByText('2 sends on their way').length).toBeGreaterThan(0);
  expect(document.body.textContent).not.toContain('home.');
});
