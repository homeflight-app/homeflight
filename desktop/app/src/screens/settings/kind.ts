import type { Destination } from '../../lib/api/types';
import { t } from '../../lib/i18n';

// Platforms 4 to 7 are phones and tablets: 5 an iPad and 7 an Android tablet.
/** What a destination is, in secondary text: somebody else's, or which device of mine. */
export function kind(d: Destination): string {
  if (d.kind === 'person') return t('add.whose_other');
  if (d.platform === 5 || d.platform === 7) return t('kind.tablet');
  return t(d.platform === 4 || d.platform === 6 ? 'kind.phone' : 'kind.computer');
}

/** The device of a destination: a folder's id is "device/folder". */
export const deviceOf = (d: Destination): string => d.id.split('/')[0]!;
