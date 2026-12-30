// Each change is saved at once, over what is saved now: another screen may have changed the rest.
import { api } from '../../lib/api';
import type { Settings } from '../../lib/api/types';

export async function save(field: keyof Settings, value: boolean): Promise<Settings> {
  const next = { ...(await api.settings()), [field]: value };
  await api.setSettings(next);
  return next;
}
