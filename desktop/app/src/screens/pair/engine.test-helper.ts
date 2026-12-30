// An engine that only says what the test makes it say.
import { vi } from 'vitest';
import { api } from '../../lib/api';
import type { AppEvent, PairFailure, PairingStep, PairStart } from '../../lib/api/types';

export function scripted() {
  const handlers = new Set<(event: AppEvent) => void>();
  const started: { id: string; start: PairStart }[] = [];
  vi.spyOn(api, 'onEvent').mockImplementation((handler) => {
    handlers.add(handler);
    return () => handlers.delete(handler);
  });
  const pairStart = vi.spyOn(api, 'pairStart').mockImplementation(async (start) => {
    const id = `s${started.length + 1}`;
    started.push({ id, start });
    return id;
  });
  const cancel = vi.spyOn(api, 'pairCancel').mockResolvedValue();
  const confirm = vi.spyOn(api, 'pairConfirm').mockResolvedValue();
  const say = (id: string, step: PairingStep) => {
    for (const handler of [...handlers]) handler({ kind: 'pairing', id, step });
  };
  const emojis = (id: string, person = false) =>
    say(id, {
      kind: 'emojis',
      emojis: ['🐶', '🐱', '🌙', '⛵'],
      peerName: `peer of ${id}`,
      platform: 1,
      person,
    });
  const fail = (id: string, reason: PairFailure = 'other') => say(id, { kind: 'failed', reason });
  /** The id of the latest pairing of a kind, once it was asked for. */
  const last = (kind: PairStart['kind']) => started.filter((s) => s.start.kind === kind).at(-1)!.id;
  return { started, pairStart, cancel, confirm, say, emojis, fail, last };
}
