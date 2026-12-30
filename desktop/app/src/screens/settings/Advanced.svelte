<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api } from '../../lib/api';
  import type { Settings } from '../../lib/api/types';
  import { t } from '../../lib/i18n';
  import { picking } from '../../lib/picking';
  import { stores } from '../../lib/stores.svelte';
  import Row from '../../lib/ui/Row.svelte';
  import { folderName } from '../home/rows';
  import Failed from './Failed.svelte';
  import Firewall from './Firewall.svelte';
  import Group from './Group.svelte';
  import Relay from './Relay.svelte';
  import { save } from './save';
  import Toggle from './Toggle.svelte';

  let settings = $state<Settings | null>(null);
  const inbox = $derived(stores.inbox);
  let unsaved = $state(false);

  async function keepSends(value: boolean): Promise<void> {
    settings = await save('guardian', value);
  }

  /** One that cannot be used changes nothing: the row says where files really go. */
  async function saveIn(path: string | null): Promise<void> {
    unsaved = false;
    try {
      stores.inbox = (await api.chooseInbox?.(path)) ?? stores.inbox;
    } catch {
      unsaved = true;
    }
  }

  async function pickInbox(): Promise<void> {
    const path = await picking(() => api.pickFolder(), null);
    if (path) await saveIn(path);
  }

  /** The row that goes back goes away: the focus stays on the one above. */
  async function back(): Promise<void> {
    const above = document.activeElement?.previousElementSibling;
    await saveIn(null);
    await tick();
    if (!unsaved && above instanceof HTMLButtonElement) above.focus();
  }

  /** The usual folder has a name of its own; of another, its last step is enough. */
  const called = (path: string) =>
    path === inbox?.standard ? t('row.in_downloads') : folderName(path);

  onMount(() => void api.settings().then((value) => (settings = value)));
</script>

<Relay />

{#if inbox}
  <Group>
    <Row
      title={t('settings.files_in')}
      value={called(inbox.path)}
      onclick={() => void pickInbox()}
    />
    {#if inbox.path !== inbox.standard}
      <Row title={t('settings.back_to_downloads')} link onclick={() => void back()} />
    {/if}
  </Group>
  {#if unsaved}
    <Failed />
  {/if}
{/if}

<Group>
  <Toggle
    title={t('settings.keep_sends')}
    detail={t('settings.keep_sends_detail')}
    value={settings?.guardian ?? null}
    onchange={keepSends}
  />
</Group>

<Firewall />
