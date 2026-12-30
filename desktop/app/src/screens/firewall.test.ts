import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from '../lib/api';
import type { FirewallState } from '../lib/api/types';
import FirewallAhead from './FirewallAhead.svelte';
import Firewall from './settings/Firewall.svelte';

afterEach(() => {
  cleanup();
  delete api.firewallState;
  delete api.openFirewall;
});

const says = (state: FirewallState) => (api.firewallState = vi.fn(async () => state));
const AHEAD = /Windows will ask whether to allow Homeflight/;
const BLOCKED = 'Windows is blocking direct connections';

async function settled(): Promise<void> {
  await new Promise((done) => setTimeout(done));
  await tick();
}

describe('before Windows asks', () => {
  it('the_page_for_adding_says_that_it_will', async () => {
    says('none');
    render(FirewallAhead);
    expect(await screen.findByText(AHEAD)).toBeTruthy();
  });

  it.each(['unknown', 'allowed', 'blocked'] as const)('with_%s_it_says_nothing', async (state) => {
    says(state);
    render(FirewallAhead);
    await settled();
    expect(screen.queryByText(AHEAD)).toBeNull();
  });
});

describe('while Windows blocks', () => {
  it('settings_say_so_and_open_the_page_of_windows', async () => {
    const read = says('blocked');
    const open = (api.openFirewall = vi.fn(async () => {}));
    render(Firewall);
    expect(await screen.findByText(BLOCKED)).toBeTruthy();
    expect(screen.getByText(/Files arrive, but may take longer/)).toBeTruthy();
    await fireEvent.click(screen.getByRole('button', { name: 'Open the firewall' }));
    expect(open).toHaveBeenCalledOnce();
    expect(read).toHaveBeenCalledOnce();
  });

  it('a_page_of_windows_that_does_not_open_is_said', async () => {
    says('blocked');
    api.openFirewall = vi.fn(async () => Promise.reject({ code: 'io' }));
    render(Firewall);
    await fireEvent.click(await screen.findByRole('button', { name: 'Open the firewall' }));
    expect((await screen.findByRole('alert')).textContent).toContain('did not work');
  });

  it.each(['unknown', 'none', 'allowed'] as const)('with_%s_it_says_nothing', async (state) => {
    says(state);
    render(Firewall);
    await settled();
    expect(screen.queryByText(BLOCKED)).toBeNull();
  });
});
