// What is pending on Home, and in what order.
import type { Invitation, Transfer } from '../../lib/api/types';
import { waits } from '../../lib/firstSend.svelte';
import { t } from '../../lib/i18n';
import { isFinal } from './rows';

type Sent<K> = { kind: K; id: string; transfer: Transfer };
type Invited<K> = { kind: K; id: string; invitation: Invitation };

export type Pending =
  /** `ask`: a person's first send. `need`: ready to be delivered. */
  | (Sent<'ask'> | Sent<'need'> | Sent<'failed'> | Sent<'open'>)
  | Invited<'expired'>
  | Invited<'invitation'>;

const BAD = ['failed', 'expired', 'declined'];
/** What only the user can solve comes first. */
const RANK = { ask: 0, need: 0, failed: 1, expired: 1, open: 2, invitation: 3 } as const;

interface Source {
  /** Newest first, as the engine lists them. */
  transfers: Transfer[];
  invitations: Invitation[];
  /** Invitations that ran out while the app was running. */
  expired: Invitation[];
  dismissed: Set<string>;
  /** First sends already answered: the engine keeps them waiting for a while. */
  answered: string[];
}

export function pending(source: Source): Pending[] {
  const { transfers, invitations, expired, dismissed, answered } = source;
  const list: Pending[] = [];
  // Questions oldest first, as they are asked alone.
  for (const x of transfers.filter(waits).sort((a, b) => a.updated - b.updated)) {
    if (!answered.includes(x.id)) list.push({ kind: 'ask', id: x.id, transfer: x });
  }
  for (const x of transfers) {
    if (x.direction !== 'sent') continue;
    if (BAD.includes(x.state.kind)) {
      if (!dismissed.has(x.id)) list.push({ kind: 'failed', id: x.id, transfer: x });
    } else if (!isFinal(x.state)) {
      const kind = x.state.kind === 'needsYou' ? 'need' : 'open';
      list.push({ kind, id: x.id, transfer: x });
    }
  }
  for (const invitation of expired) {
    list.push({ kind: 'expired', id: invitation.id, invitation });
  }
  for (const invitation of invitations) {
    if (!expired.some((old) => old.id === invitation.id)) {
      list.push({ kind: 'invitation', id: invitation.id, invitation });
    }
  }
  return list.sort((a, b) => RANK[a.kind] - RANK[b.kind]);
}

/** Up to four rows; from five, three and "Show more", so that the places stay in sight. */
export function shownRows(list: Pending[], all: boolean): Pending[] {
  return all || list.length <= 4 ? list : list.slice(0, 3);
}

const MOVING = ['preparing', 'sending', 'retrying'];

/** The title over the rows: it only counts them. */
export function groupTitle(list: Pending[], online: boolean): string {
  if (!online) return t('home.offline');
  const going = list.every(
    (item) => item.kind === 'open' && MOVING.includes(item.transfer.state.kind),
  );
  return t(going ? 'home.going_many' : 'home.pending', { count: list.length });
}

/** What is not listed under Home again: the rows, or without them what the flight above shows. */
export function listed(transfers: Transfer[], rows: Pending[], above?: Transfer): Transfer[] {
  const ids = new Set(rows.length ? rows.map((item) => item.id) : [above?.id]);
  return transfers.filter((x) => !ids.has(x.id));
}
