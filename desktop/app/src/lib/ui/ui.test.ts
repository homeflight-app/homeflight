import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import Banner from './Banner.svelte';
import BigButton from './BigButton.svelte';
import Dialog from './Dialog.svelte';
import Flight from './Flight.svelte';
import Item from './Item.svelte';
import Picture from './Picture.svelte';
import { find } from './pictures';
import Place from './Place.svelte';
import Row from './Row.svelte';
import Say from './Say.svelte';

const text = (value: string) =>
  createRawSnippet(() => ({
    render: () => `<span>${value}</span>`,
  }));

afterEach(cleanup);

describe('ui', () => {
  it('row_is_a_button_when_clickable', async () => {
    const onclick = vi.fn();
    const first = render(Row, { title: 'Photos', detail: '3 files', onclick });
    const row = screen.getByRole('button', { name: /Photos/ });
    await fireEvent.click(row);
    expect(onclick).toHaveBeenCalledOnce();

    first.unmount();
    render(Row, { title: 'Photos', detail: '3 files' });
    expect(screen.queryByRole('button')).toBeNull();
  });

  it('dialog_closes_on_escape', async () => {
    const onclose = vi.fn();
    render(Dialog, {
      title: 'Remove folder',
      text: 'It stays on this computer.',
      buttons: text('Cancel'),
      onclose,
    });
    const dialog = screen.getByRole('dialog');
    expect(dialog.hasAttribute('open')).toBe(true);
    expect(screen.getByText('Remove folder')).toBeTruthy();
    expect(screen.getByText('It stays on this computer.')).toBeTruthy();
    await fireEvent.keyDown(dialog, { key: 'Escape' });
    expect(onclose).toHaveBeenCalledOnce();
    expect(dialog.hasAttribute('open')).toBe(false);
  });

  it('big_button_has_an_accessible_name', () => {
    render(BigButton, { children: text('Continue') });
    const button = screen.getByRole('button', { name: 'Continue' });
    expect(button.getAttribute('type')).toBe('button');
  });

  it('banner_error_is_an_alert', () => {
    render(Banner, { tone: 'error', children: text('Could not send') });
    expect(screen.getByRole('alert').textContent).toContain('Could not send');
  });

  it('flight_is_a_progressbar_with_from_and_to', () => {
    render(Flight, {
      from: 'This computer',
      to: 'Living room',
      state: { kind: 'sending', percent: 40 },
    });
    const bar = screen.getByRole('progressbar', { name: 'From This computer to Living room' });
    expect(bar.getAttribute('aria-valuenow')).toBe('40');
  });

  it('a_waiting_flight_has_no_value', () => {
    const first = render(Flight, { from: 'A', to: 'B', state: { kind: 'needsYou' } });
    expect(screen.getByRole('progressbar').hasAttribute('aria-valuenow')).toBe(false);

    first.unmount();
    render(Flight, { from: 'A', to: 'B', state: { kind: 'sending', percent: 40 }, offline: true });
    expect(screen.getByRole('progressbar').hasAttribute('aria-valuenow')).toBe(false);
  });

  it('a_retrying_flight_keeps_its_place', async () => {
    const view = render(Flight, { from: 'A', to: 'B', state: { kind: 'sending', percent: 40 } });
    screen.getByRole('progressbar');
    await view.rerender({ state: { kind: 'retrying' } });
    expect(screen.getByRole('progressbar').getAttribute('aria-valuenow')).toBe('40');
  });

  it('a_flight_that_waits_for_its_answer_stays_where_it_was', async () => {
    const view = render(Flight, { from: 'A', to: 'B', state: { kind: 'sending', percent: 100 } });
    const bird = () => view.container.querySelector<SVGElement>('.bird')?.style.transform;
    const there = bird();
    await view.rerender({ state: { kind: 'waiting', reason: { kind: 'confirmation' } } });
    expect(there).toBeTruthy();
    expect(bird()).toBe(there);
  });

  it('a_delivered_flight_leaves_after_resting', async () => {
    vi.useFakeTimers();
    const onleft = vi.fn();
    render(Flight, { from: 'A', to: 'B', state: { kind: 'delivered', time: 0 }, onleft });
    await vi.advanceTimersByTimeAsync(1400);
    expect(screen.queryByRole('progressbar')).not.toBeNull();
    await vi.advanceTimersByTimeAsync(800);
    expect(screen.queryByRole('progressbar')).toBeNull();
    expect(onleft).toHaveBeenCalledOnce();
    vi.useRealTimers();
  });

  it('say_shows_its_chip_text', () => {
    render(Say, { text: 'Living room is off', chip: 'waiting' });
    expect(screen.getByRole('heading', { name: 'Living room is off' })).toBeTruthy();
    expect(screen.getByText('Waiting')).toBeTruthy();
  });

  const study = {
    id: 'a',
    kind: 'ownDevice' as const,
    name: 'Living room',
    folder: null,
    platform: 2,
    lastUsed: 0,
  };

  it('a_place_is_one_button_named_by_the_destination', async () => {
    const onclick = vi.fn();
    render(Place, { destination: study, onclick });
    expect(screen.getAllByRole('button')).toHaveLength(1);
    await fireEvent.click(screen.getByRole('button', { name: 'Send to Living room' }));
    expect(onclick).toHaveBeenCalledOnce();
  });

  it('a_person_place_shows_the_initial', () => {
    render(Place, {
      destination: { ...study, kind: 'person', name: 'ana' },
      onclick: () => {},
    });
    const place = screen.getByRole('button', { name: 'Send to ana' });
    expect(place.querySelector('[data-letter]')?.getAttribute('data-letter')).toBe('A');
  });

  it('an_item_reads_title_sub_time', () => {
    render(Item, { glyph: 'doc', title: 'Tickets.pdf', sub: 'Delivered', time: '16:30' });
    expect(screen.getByRole('group', { name: 'Tickets.pdf, Delivered, 16:30' })).toBeTruthy();
  });

  it('a_picture_shows_its_word', () => {
    render(Picture, { emoji: '\u{1F436}' });
    expect(screen.getByText('dog')).toBeTruthy();
  });

  it('an_unknown_picture_shows_the_string', () => {
    const { container } = render(Picture, { emoji: '\u{1F9FF}' });
    expect(container.textContent?.trim()).toBe('\u{1F9FF}');
    expect(container.querySelector('svg')).toBeNull();
  });

  it('pictures_find_ignores_the_variation_selector', () => {
    expect(find('\u{1F436}\uFE0F')).toEqual(find('\u{1F436}'));
    expect(find('\u{1F436}')?.index).toBe(0);
  });
});
