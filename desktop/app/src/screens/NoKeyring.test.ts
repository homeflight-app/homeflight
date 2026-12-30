import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import NoKeyring from './NoKeyring.svelte';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('NoKeyring', () => {
  it('names_what_to_install_and_tries_again', async () => {
    const retry = vi.fn();
    render(NoKeyring, { onretry: retry });
    const text = screen.getByText(/gnome-keyring/);
    expect(text.textContent).toContain('KWallet');
    expect(text.textContent).toContain('KeePassXC');
    await fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(retry).toHaveBeenCalledOnce();
  });

  it.each([
    ['MacIntel', /Keychain Access/],
    ['Win32', /Sign out of Windows/],
    ['Linux x86_64', /keyring is locked/],
  ])('says_what_to_do_with_a_closed_one_on_%s', (platform, text) => {
    vi.spyOn(navigator, 'platform', 'get').mockReturnValue(platform);
    render(NoKeyring, { locked: true });
    expect(screen.getByText(text)).toBeTruthy();
    expect(screen.queryByText(/gnome-keyring/)).toBeNull();
    expect(screen.getByRole('button', { name: 'Try again' })).toBeTruthy();
  });
});
