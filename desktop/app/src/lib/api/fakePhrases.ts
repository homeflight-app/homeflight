// The fake engine's phrases.
import type { Phrase, SendState } from './types';

export type FakeState = Extract<
  SendState,
  { kind: 'preparing' | 'sending' | 'waiting' | 'delivered' | 'failed' | 'cancelled' }
>;

export function phrase(key: string, params: [string, string][] = []): Phrase {
  return { key, params };
}

export function now(): number {
  return Math.floor(Date.now() / 1000);
}

export function statePhrase(state: FakeState, name: string, count: number): Phrase {
  switch (state.kind) {
    case 'preparing':
      return count === 1
        ? phrase('state.preparing.one')
        : phrase('state.preparing.other', [['count', String(count)]]);
    case 'sending':
      return phrase('state.sending', [
        ['name', name],
        ['percent', String(state.percent)],
      ]);
    case 'waiting':
      return phrase('state.waiting_on', [['name', name]]);
    case 'delivered':
      return phrase('state.delivered', [['time', String(state.time)]]);
    case 'failed':
      return phrase('state.failed', [['time', String(state.time)]]);
    case 'cancelled':
      return phrase('state.cancelled', [['time', String(state.time)]]);
  }
}
