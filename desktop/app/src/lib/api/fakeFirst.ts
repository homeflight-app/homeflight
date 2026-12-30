// The fake engine's first send of a person, a person who ends the relation, and clearing the list.
import { now, phrase } from './fakePhrases';
import type { AppEvent, Destination, Transfer } from './types';

const BEA_ID = 'bbbbccccddddeeee';

export interface FakeFirstHost {
  transfers: Transfer[];
  destinations(): Destination[];
  setDestinations(list: Destination[]): void;
  emit(event: AppEvent): void;
}

export function fakeFirst(host: FakeFirstHost) {
  let seq = 0;

  function change(transfer: Transfer, state: Transfer['state']): void {
    Object.assign(transfer, { state, updated: now() });
    host.emit({ kind: 'transfer', transfer: { ...transfer } });
  }

  return {
    /** Bea, who invited this computer, sends for the first time. */
    firstSend(names: string[]): void {
      if (!host.destinations().some((d) => d.id === BEA_ID)) {
        const bea: Destination = {
          id: BEA_ID,
          kind: 'person',
          name: 'Bea',
          folder: null,
          platform: 6,
          lastUsed: 0,
        };
        host.setDestinations([...host.destinations(), bea]);
        host.emit({ kind: 'destinations' });
      }
      const transfer: Transfer = {
        id: `f${++seq}`,
        direction: 'received',
        peer: BEA_ID,
        peerName: 'Bea',
        names,
        bytes: names.length * 1024 * 1024,
        state: { kind: 'waiting', reason: { kind: 'accept' } },
        phrase: phrase('state.waiting_accept'),
        updated: now(),
        folder: null,
        path: null,
        note: null,
        action: null,
      };
      host.transfers.unshift(transfer);
      host.emit({ kind: 'transfer', transfer: { ...transfer } });
      const { id, bytes } = transfer;
      host.emit({ kind: 'firstSend', id, from: BEA_ID, count: names.length, bytes });
    },
    async acceptFirst(id: string, accept: boolean): Promise<void> {
      const waiting = host.transfers.find((x) => x.id === id && x.state.kind === 'waiting');
      if (!waiting) throw Object.assign(new Error('nothing waits'), { code: 'usage' });
      change(waiting, { kind: accept ? 'delivered' : 'declined', time: now() });
    },
    async clearHistory(): Promise<void> {
      // Only an end has a time; one that failed for want of space may go on.
      const going = host.transfers.filter((t) => !('time' in t.state) || t.canCancel);
      host.transfers.splice(0, host.transfers.length, ...going);
      host.emit({ kind: 'history' });
    },
    /** The person `name` removes this computer. */
    endedBy(name: string): void {
      host.setDestinations(
        host.destinations().map((d) => (d.name === name ? { ...d, ended: true } : d)),
      );
      host.emit({ kind: 'destinations' });
    },
  };
}
