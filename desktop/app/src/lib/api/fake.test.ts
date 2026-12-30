import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fake } from './fake';
import type { AppEvent, PairingStep } from './types';

describe('fake', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('a_fake_send_ends_delivered', async () => {
    const [dest] = await fake.destinations();
    const states: string[] = [];
    const percents: number[] = [];
    const stop = fake.onEvent((event) => {
      if (event.kind !== 'transfer' || event.transfer.direction !== 'sent') return;
      states.push(event.transfer.state.kind);
      if (event.transfer.state.kind === 'sending') percents.push(event.transfer.state.percent);
    });
    const id = await fake.sendFiles(dest.id, ['/home/me/Pictures/beach.jpg']);
    expect(states).toEqual(['preparing']);
    await vi.advanceTimersByTimeAsync(1000);
    stop();
    expect(percents[0]).toBe(0);
    expect(percents.at(-1)).toBe(100);
    const sent = (await fake.transfers()).find((t) => t.id === id);
    expect(sent?.state.kind).toBe('delivered');
    expect(sent?.phrase.key).toBe('state.delivered');
  });

  it('a_fake_pairing_adds_a_destination', async () => {
    const before = (await fake.destinations()).length;
    const steps: PairingStep[] = [];
    const stop = fake.onEvent((event) => {
      if (event.kind === 'pairing') steps.push(event.step);
    });
    const id = await fake.pairStart({ kind: 'inviteOwnCode' });
    expect(steps[0]).toEqual({ kind: 'showCode', code: '123456789' });
    await vi.advanceTimersByTimeAsync(400);
    const emojis = steps[1];
    expect(emojis?.kind).toBe('emojis');
    if (emojis?.kind === 'emojis') expect(emojis.emojis).toHaveLength(4);
    await fake.pairConfirm(id, true);
    stop();
    expect((await fake.destinations()).length).toBe(before + 1);
    expect(steps.at(-1)).toMatchObject({ kind: 'paired' });
  });

  it('events_reach_every_listener', async () => {
    const first: AppEvent[] = [];
    const second: AppEvent[] = [];
    const stopFirst = fake.onEvent((event) => first.push(event));
    const stopSecond = fake.onEvent((event) => second.push(event));
    const [dest] = await fake.destinations();
    await fake.renameDestination(dest.id, `${dest.name} again`);
    stopFirst();
    stopSecond();
    await fake.renameDestination(dest.id, dest.name);
    expect(first.filter((event) => event.kind === 'destinations')).toHaveLength(1);
    expect(second.filter((event) => event.kind === 'destinations')).toHaveLength(1);
  });

  it('unsubscribe_stops_events', () => {
    const seen: AppEvent[] = [];
    const stop = fake.onEvent((event) => seen.push(event));
    fake.receive(['one.jpg']);
    const before = seen.length;
    stop();
    fake.receive(['two.jpg']);
    expect(before).toBeGreaterThan(0);
    expect(seen.length).toBe(before);
  });

  it('clearing_the_history_leaves_what_waits', async () => {
    const [dest] = await fake.destinations();
    fake.receive(['one.jpg']);
    fake.offline(dest.id);
    const waits = await fake.sendFiles(dest.id, ['/home/me/Pictures/beach.jpg']);
    const seen: string[] = [];
    const stop = fake.onEvent((event) => seen.push(event.kind));
    await fake.clearHistory();
    stop();
    expect(seen).toEqual(['history']);
    expect((await fake.transfers()).map((t) => t.id)).toEqual([waits]);
  });
});
