// The sentences of a pending thing, the same on Home and in the sheet of its row.
import type { Transfer } from '../../lib/api/types';
import { t } from '../../lib/i18n';
import { stores } from '../../lib/stores.svelte';
import { counted, peerOf, said } from './rows';

export const isPerson = (x: Transfer) =>
  stores.destinations.find((d) => d.id === x.peer)?.kind === 'person';

export function goingTitle(x: Transfer): string {
  const name = peerOf(x);
  if (x.note) return t(x.note.text === null ? 'home.going_link' : 'home.going_text', { name });
  return counted('home.going_', x.names, { name });
}

/** Why a send ended badly: the reason alone, with no explanation under it. */
export function failTitle(x: Transfer): string {
  const { state } = x;
  const name = peerOf(x);
  if (state.kind !== 'failed') return t(`fail.${state.kind}`, { name });
  if (state.reason === 'noSpace') {
    return t(isPerson(x) ? 'fail.space_person' : 'fail.space', { name });
  }
  return t(`fail.${state.reason}`, { name });
}

/** Whether nothing moves until the other side is there. */
const off = (x: Transfer) =>
  x.state.kind === 'heldBy' || (x.state.kind === 'waiting' && x.state.reason.kind === 'deviceOn');
const reason = (x: Transfer) => (x.state.kind === 'waiting' ? x.state.reason.kind : undefined);

/** Whether it is one of the user's devices that is not there. */
export const deviceOff = (x: Transfer) => off(x) && !isPerson(x);

/** The state of a waiting row, in about three words. */
export function waitState(x: Transfer, online: boolean): string {
  return t(online && deviceOff(x) ? 'pending.off' : 'chip.waiting');
}

/** What is said while waiting follows the reason. */
export function waitTitle(x: Transfer, online: boolean): string {
  if (!online) return t('home.offline');
  if (reason(x) === 'quotaToday') return t('chip.waiting');
  return t(deviceOff(x) ? 'home.off' : 'home.waiting_for', { name: peerOf(x) });
}

export function waitLine(x: Transfer, online: boolean): string {
  if (!online) return t('home.offline_text');
  // The engine's sentences have no full stop.
  return reason(x) === 'deviceOn' ? t('pending.off_text') : `${said(x)}.`;
}
