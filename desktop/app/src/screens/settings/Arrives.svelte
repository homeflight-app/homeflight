<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import type { Folder, Settings } from '../../lib/api/types';
  import { t } from '../../lib/i18n';
  import { picking } from '../../lib/picking';
  import BigButton from '../../lib/ui/BigButton.svelte';
  import Dialog from '../../lib/ui/Dialog.svelte';
  import Icon from '../../lib/ui/Icon.svelte';
  import Row from '../../lib/ui/Row.svelte';
  import Failed from './Failed.svelte';
  import Group from './Group.svelte';
  import Toggle from './Toggle.svelte';

  interface Props {
    /** The folder that was clicked; the page's Escape closes it first. */
    open: string | null;
    onopen: (id: string) => void;
    actsAlone: boolean;
    settings: Settings | null;
    onchange: (field: keyof Settings, value: boolean) => Promise<unknown>;
  }

  const { open, onopen, actsAlone, settings, onchange: change }: Props = $props();

  let folders = $state<Folder[]>([]);
  let removing = $state<Folder | null>(null);
  let failed = $state(false);

  onMount(() => void api.folders().then((list) => (folders = list)));

  async function addFolder(): Promise<void> {
    const path = await picking(() => api.pickFolder(), null);
    if (!path) return;
    const label = path.split(/[\\/]/).filter(Boolean).pop() ?? path;
    failed = false;
    try {
      const folder = await api.addFolder(path, label);
      folders = [...folders, folder];
    } catch {
      failed = true;
    }
  }

  async function removeFolder(): Promise<void> {
    const target = removing!;
    failed = false;
    try {
      await api.removeFolder(target.id);
      folders = folders.filter((folder) => folder.id !== target.id);
    } catch {
      failed = true;
    }
    removing = null;
  }

  const focus = (node: HTMLElement) => {
    node.querySelector('button')?.focus();
  };
</script>

{#snippet chevron()}
  <Icon name="chevron" />
{/snippet}

<Group label={t('settings.arrives')}>
  {#each folders as folder (folder.id)}
    {#if open === folder.id}
      <div {@attach focus}>
        <Row title={folder.label} detail={folder.path}>
          {#snippet trailing()}
            <BigButton variant="plain" onclick={() => (removing = folder)}>
              {t('settings.remove_this')}
            </BigButton>
          {/snippet}
        </Row>
      </div>
    {:else}
      <Row
        title={folder.label}
        detail={folder.path}
        trailing={chevron}
        onclick={() => onopen(folder.id)}
      />
    {/if}
  {/each}
  <Row title={t('settings.add_folder')} link onclick={() => void addFolder()} />
  {#if actsAlone}
    <Toggle
      title={t('settings.open_links')}
      value={settings?.openLinks ?? null}
      onchange={(value) => change('openLinks', value)}
    />
    <Toggle
      title={t('settings.copy_texts')}
      value={settings?.copyTexts ?? null}
      onchange={(value) => change('copyTexts', value)}
    />
  {/if}
</Group>
{#if failed}
  <Failed />
{/if}

{#if removing}
  <Dialog
    question
    title={t('settings.remove_folder_title')}
    text={t('settings.remove_folder_text')}
    onclose={() => (removing = null)}
  >
    {#snippet buttons()}
      <BigButton variant="danger" onclick={() => void removeFolder()}>
        {t('settings.remove_this')}
      </BigButton>
      <BigButton variant="plain" onclick={() => (removing = null)}>{t('common.cancel')}</BigButton>
    {/snippet}
  </Dialog>
{/if}
