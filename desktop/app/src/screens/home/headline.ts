// What Home says: the first of these that applies.
import type { Transfer } from '../../lib/api/types';
import { isFinal } from './rows';

export type Headline = {
  kind: 'failed' | 'needsYou' | 'going' | 'offline' | 'waiting' | 'invitation' | 'quiet' | 'ready';
  transfer?: Transfer;
  /** The unfinished sends. */
  count?: number;
};

const BAD = ['failed', 'expired', 'declined'];
const MOVING = ['preparing', 'sending', 'retrying'];
const WAITING = ['heldBy', 'waiting'];

/** `transfers` newest first, as the engine lists them; `invitations` are those that wait. */
export function headline(
  transfers: Transfer[],
  invitations: unknown[],
  dismissed: Set<string>,
  online: boolean,
): Headline {
  const sent = transfers.filter((transfer) => transfer.direction === 'sent');
  const failed = sent.find((x) => BAD.includes(x.state.kind) && !dismissed.has(x.id));
  const open = sent.filter((transfer) => !isFinal(transfer.state));
  const count = open.length;
  if (failed) return { kind: 'failed', transfer: failed, count };
  const needsYou = open.find((x) => x.state.kind === 'needsYou');
  if (needsYou) return { kind: 'needsYou', transfer: needsYou, count };
  const going = open.find((x) => MOVING.includes(x.state.kind));
  if (going) return { kind: 'going', transfer: going, count };
  if (!online && count > 0) return { kind: 'offline', transfer: open[0], count };
  // Said even with nothing pending: what someone waits for cannot arrive.
  if (!online && invitations.length === 0) return { kind: 'offline' };
  const waiting = open.find((x) => WAITING.includes(x.state.kind));
  if (waiting) return { kind: 'waiting', transfer: waiting, count };
  if (invitations.length > 0) return { kind: 'invitation' };
  return { kind: transfers.length > 0 ? 'quiet' : 'ready' };
}
