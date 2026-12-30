<script lang="ts">
  import { api } from '../../lib/api';
  import type { Destination } from '../../lib/api/types';
  import { t } from '../../lib/i18n';
  import BigButton from '../../lib/ui/BigButton.svelte';
  import Dialog from '../../lib/ui/Dialog.svelte';
  import Row from '../../lib/ui/Row.svelte';
  import Failed from './Failed.svelte';
  import Group from './Group.svelte';
  import { kind } from './kind';
  import Name from './Name.svelte';

  interface Props {
    destination: Destination;
    /** The labels of the folders this device shares. */
    folders?: string[];
    onrename: (name: string) => void;
    onremoved: () => void;
  }

  const { destination, folders = [], onrename, onremoved }: Props = $props();

  let asking = $state(false);
  let failed = $state(false);

  const person = $derived(destination.kind === 'person');
  const action = $derived(t(person ? 'settings.remove_person' : 'settings.remove_device'));
  const happens = $derived(
    t(person ? 'settings.remove_person_text' : 'settings.remove_device_text', {
      name: destination.name,
    }),
  );

  async function rename(name: string): Promise<void> {
    await api.renameDestination(destination.id, name);
    onrename(name);
  }

  async function remove(): Promise<void> {
    failed = false;
    try {
      await api.removeDestination(destination.id);
    } catch {
      asking = false;
      failed = true;
      return;
    }
    onremoved();
  }
</script>

<!-- What it is: "Computer · Photos", or that it is somebody else's. -->
<Group
  foot={person || folders.length > 0 ? [kind(destination), ...folders].join(' · ') : undefined}
>
  <Name value={destination.name} onsave={rename} />
</Group>

<Group>
  <Row title={action} link onclick={() => (asking = true)} />
</Group>
{#if failed}
  <Failed />
{/if}

{#if asking}
  <Dialog
    question
    title={t('settings.remove_destination_title', { name: destination.name })}
    text={happens}
    onclose={() => (asking = false)}
  >
    {#snippet buttons()}
      <BigButton variant="danger" onclick={() => void remove()}>
        {t('settings.remove_this')}
      </BigButton>
      <BigButton variant="plain" onclick={() => (asking = false)}>{t('common.cancel')}</BigButton>
    {/snippet}
  </Dialog>
{/if}
