import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from '../../lib/api';
import Settings from '../Settings.svelte';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('the pages of the website', () => {
  it('privacy_and_terms_open_in_the_browser_and_one_that_does_not_is_said', async () => {
    const open = vi.spyOn(api, 'openPage').mockResolvedValue();
    render(Settings);
    // They close the first page, after the version.
    const quit = screen.getByRole('button', { name: /^Quit/ });
    const version = screen.getByText(/^Version \d/);
    expect(quit.compareDocumentPosition(version)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    await fireEvent.click(screen.getByRole('link', { name: 'Privacy' }));
    await fireEvent.click(screen.getByRole('link', { name: 'Terms of use' }));
    expect(open.mock.calls).toEqual([['privacy'], ['terms']]);
    expect(screen.queryByRole('alert')).toBeNull();
    open.mockRejectedValue({ code: 'io' });
    await fireEvent.click(screen.getByRole('link', { name: 'Privacy' }));
    expect(await screen.findByRole('alert')).toBeTruthy();
  });
});
