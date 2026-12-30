import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from '../lib/api';
import type { PairFailure } from '../lib/api/types';
import Confirm from './Confirm.svelte';

const ID = 'p1';
const EMOJIS: [string, string, string, string] = ['🐶', '🐱', '🌙', '⛵'];

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function show(props: Record<string, unknown> = {}) {
  return render(Confirm, {
    id: ID,
    name: 'Kitchen PC',
    emojis: EMOJIS,
    person: false,
    inviter: true,
    theyScanned: false,
    ...props,
  });
}

describe('Confirm', () => {
  it('confirm_asks_with_the_peer_name_and_four_words', async () => {
    const confirm = vi.spyOn(api, 'pairConfirm');
    show();
    expect(
      screen.getByRole('heading', { name: 'Does Kitchen PC show these pictures?' }),
    ).toBeTruthy();
    expect(screen.getByRole('img').getAttribute('aria-label')).toBe('dog, cat, moon, sailboat');
    for (const word of ['dog', 'cat', 'moon', 'sailboat']) {
      expect(screen.getByText(word)).toBeTruthy();
    }
    await fireEvent.click(screen.getByRole('button', { name: 'Yes, the same' }));
    expect(confirm).toHaveBeenCalledWith(ID, true);
  });

  it('who_was_invited_is_asked_to_compare_too', () => {
    show({ name: 'Luis', person: true, inviter: false });
    expect(screen.getByRole('heading', { name: 'Does Luis show these pictures?' })).toBeTruthy();
    expect(screen.getByText('Look at both screens together, or call each other.')).toBeTruthy();
  });

  it('no_refuses_and_closes_even_if_the_engine_says_nothing', async () => {
    const confirm = vi.spyOn(api, 'pairConfirm').mockReturnValue(new Promise<void>(() => {}));
    const onclose = vi.fn();
    show({ onclose });
    await fireEvent.click(screen.getByRole('button', { name: 'No' }));
    expect(confirm).toHaveBeenCalledWith(ID, false);
    expect(onclose).toHaveBeenCalledOnce();
  });

  it('a_yes_the_engine_refuses_says_so', async () => {
    vi.spyOn(api, 'pairConfirm').mockRejectedValue({ code: 'io' });
    show();
    await fireEvent.click(screen.getByRole('button', { name: 'Yes, the same' }));
    expect(await screen.findByRole('heading', { name: 'It did not work' })).toBeTruthy();
  });

  it('a_pairing_done_is_told_to_the_app', async () => {
    const ondone = vi.fn();
    show({ ondone });
    await api.pairConfirm(ID, true);
    expect(ondone).toHaveBeenCalledWith('Kitchen PC');
  });

  it('each_failure_has_its_sentence', () => {
    const sentences: [PairFailure, string][] = [
      ['used', 'That code no longer works'],
      ['expired', 'That code no longer works'],
      ['refused', 'They have not been joined'],
      ['timeout', 'The other device does not answer'],
      ['already', 'That device is already added'],
      ['notFromCamera', 'It did not work'],
      ['other', 'It did not work'],
    ];
    for (const [failure, sentence] of sentences) {
      const view = show({ failure });
      expect(screen.getByRole('heading').textContent).toBe(sentence);
      view.unmount();
    }
  });
});
