import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from '../../lib/api';
import { fake } from '../../lib/api/fake';
import { retry, stores } from '../../lib/stores.svelte';
import Home from '../Home.svelte';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const failed = () => stores.transfers.filter((x) => x.state.kind === 'failed');

describe('send again', () => {
  it('takes_the_old_one_out_unless_it_cannot', async () => {
    render(Home);
    const [to] = await api.destinations();
    fake.failNext();
    const id = await api.sendFiles(to!.id, ['/home/me/Pictures/beach.jpg']);
    const again = await screen.findByRole('button', { name: 'Send again' }, { timeout: 4000 });

    vi.spyOn(api, 'retry').mockRejectedValueOnce({ code: 'io' });
    await expect(retry(id)).rejects.toBeTruthy();
    expect(failed()).toHaveLength(1);

    vi.mocked(api.retry).mockRejectedValueOnce({ code: 'noSpace' });
    await fireEvent.click(again);
    await vi.waitFor(() => expect(document.body.textContent).toContain('no space on this device'));
    expect(failed()).toHaveLength(1);

    await fireEvent.click(again);
    await vi.waitFor(() => expect(stores.transfers.some((x) => x.id === id)).toBe(false));
    expect(screen.queryByRole('button', { name: 'Send again' })).toBeNull();
    expect((await api.transfers()).some((x) => x.id === id)).toBe(false);
  });
});
