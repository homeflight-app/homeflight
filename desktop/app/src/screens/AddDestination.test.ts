import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../App.svelte';
import { api } from '../lib/api';
import AddDestination from './AddDestination.svelte';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const click = (name: string | RegExp) => fireEvent.click(screen.getByRole('button', { name }));

describe('AddDestination', () => {
  it('asks_which_device_and_goes_back_step_by_step', async () => {
    const onclose = vi.fn();
    render(AddDestination, { onclose });
    expect(screen.getByRole('heading', { name: 'Whose is the other device?' })).toBeTruthy();
    await click(/^Mine/);
    await click('A computer');
    expect(screen.getByRole('textbox', { name: 'Type the other device’s numbers' })).toBeTruthy();
    await click('Back');
    await click('A phone or a tablet');
    await click('Type the other device’s numbers');
    await click('Show a code here');
    await fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.getByRole('heading', { name: 'Which device is it?' })).toBeTruthy();
    await click('Back');
    expect(onclose).not.toHaveBeenCalled();
    await click('Back');
    expect(onclose).toHaveBeenCalledOnce();
  });

  it('a_pairing_stays_on_its_step_in_the_background', async () => {
    render(App);
    await fireEvent.click(await screen.findByRole('button', { name: 'Add' }));
    await click(/^Mine/);
    await click('A computer');
    await fireEvent.input(screen.getByRole('textbox'), { target: { value: '123456789' } });
    const question = 'Does Kitchen PC show these pictures?';
    expect(await screen.findByText(question, {}, { timeout: 2000 })).toBeTruthy();
    window.dispatchEvent(new Event('blur'));
    document.dispatchEvent(new Event('visibilitychange'));
    expect(screen.getByText(question)).toBeTruthy();
    await api.pairConfirm('none', false);
  });
});
