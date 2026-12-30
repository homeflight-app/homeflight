import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from '../../lib/api';
import type { Inbox } from '../../lib/api/types';
import { stores } from '../../lib/stores.svelte';
import Advanced from './Advanced.svelte';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('where files are saved', () => {
  const standard = '/home/me/Downloads/Homeflight';
  const usual: Inbox = { path: standard, standard };
  const row = () => screen.getByRole('button', { name: /^Save files in/ });
  const back = () => screen.queryByRole('button', { name: 'Back to Downloads' });
  const choose = vi.fn(async (path: string | null): Promise<Inbox> => {
    return { ...usual, path: path ?? standard };
  });

  beforeEach(() => {
    choose.mockClear();
    api.chooseInbox = choose;
    stores.inbox = usual;
  });

  afterEach(() => {
    delete api.chooseInbox;
    stores.inbox = null;
  });

  it('one_click_opens_the_picker_and_the_usual_one_has_a_way_back', async () => {
    const pick = vi.spyOn(api, 'pickFolder').mockResolvedValue('/home/me/Photos');
    render(Advanced);
    expect(row().textContent).toContain('Downloads › Homeflight');
    expect(back()).toBeNull();
    await fireEvent.click(row());
    expect(pick).toHaveBeenCalledOnce();
    expect(screen.queryByRole('dialog')).toBeNull();
    await vi.waitFor(() => expect(row().textContent).toContain('Photos'));
    expect(choose).toHaveBeenLastCalledWith('/home/me/Photos');
    back()!.focus();
    await fireEvent.click(back()!);
    await vi.waitFor(() => expect(row().textContent).toContain('Downloads › Homeflight'));
    expect(choose).toHaveBeenLastCalledWith(null);
    expect(back()).toBeNull();
    await vi.waitFor(() => expect(document.activeElement).toBe(row()));
  });

  it('one_that_cannot_be_or_none_leaves_the_real_one', async () => {
    const pick = vi.spyOn(api, 'pickFolder').mockResolvedValue('/');
    choose.mockRejectedValueOnce({ code: 'inbox' });
    render(Advanced);
    await fireEvent.click(row());
    await vi.waitFor(() => expect(choose).toHaveBeenCalledWith('/'));
    expect(row().textContent).toContain('Downloads › Homeflight');
    pick.mockResolvedValue(null);
    await fireEvent.click(row());
    await vi.waitFor(() => expect(pick).toHaveBeenCalledTimes(2));
    expect(choose).toHaveBeenCalledOnce();
  });
});
