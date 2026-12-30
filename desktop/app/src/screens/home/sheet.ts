// What the sheet of a row says.
import type { Transfer } from '../../lib/api/types';
import { t } from '../../lib/i18n';
import { time } from '../../lib/i18n/format';
import { goesOn, said } from './rows';
import { failTitle } from './words';

export interface Sheet {
  when: string;
  content?: string;
  note?: string;
}

/** Why a send ended badly, or nothing. */
function failure(x: Transfer): string | undefined {
  if (goesOn(x)) return said(x);
  return ['declined', 'expired', 'failed'].includes(x.state.kind) ? failTitle(x) : undefined;
}

/** `day` is the label of the row's day; `gone` says that what it names is not there any more. */
export function sheet(x: Transfer, day: string, gone: boolean): Sheet {
  const sent = x.direction === 'sent';
  const at = `${day}, ${time(x.updated)}`;
  const why = sent ? failure(x) : undefined;
  const { kind } = x.state;
  const end =
    kind === 'delivered'
      ? t('row.delivered')
      : kind === 'cancelled'
        ? t('row.cancelled')
        : undefined;
  // Received, or failed (the reason goes below): only the date.
  const when = !sent || why ? at : end ? `${at} · ${end}` : `${day} · ${said(x)}`;
  if (gone) return { when, note: t('item.moved') };
  const content = x.note ? (x.note.text ?? x.note.linkHost ?? undefined) : undefined;
  return { when, content, note: why };
}
