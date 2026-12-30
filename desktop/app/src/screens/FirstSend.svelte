<script lang="ts">
  import { tick } from 'svelte';
  import type { Transfer } from '../lib/api/types';
  import { answer, firstSends, putOff, question } from '../lib/firstSend.svelte';
  import { t } from '../lib/i18n';
  import { stores } from '../lib/stores.svelte';
  import BigButton from '../lib/ui/BigButton.svelte';
  import Dialog from '../lib/ui/Dialog.svelte';
  import { asks } from './home/rows';

  const asking = $derived(firstSends.rows ? undefined : question());

  let failed = $state<string | null>(null);
  let busy = $state(false);
  let before: HTMLElement | null = null;

  // The focus goes back to where it was once nothing is left to ask.
  $effect.pre(() => {
    if (asking) before ??= document.activeElement as HTMLElement | null;
    else if (before) {
      const back = before;
      before = null;
      void tick().then(() => back.focus());
    }
  });

  function name(x: Transfer): string {
    return stores.destinations.find((d) => d.id === x.peer)?.name ?? x.peerName;
  }

  async function reply(x: Transfer, accept: boolean): Promise<void> {
    if (busy) return;
    busy = true;
    failed = null;
    try {
      await answer(x, accept);
    } catch {
      failed = x.id;
    }
    busy = false;
  }
</script>

{#if asking}
  {#key asking.id}
    <Dialog
      title={asks(asking, name(asking))}
      text={[failed === asking.id && t('first.failed'), t('first.all_waiting')]
        .filter(Boolean)
        .join(' ')}
      focusSelf
      sudden={firstSends.wanted !== asking.id}
      onclose={putOff}
    >
      {#snippet buttons()}
        <BigButton variant="plain" onclick={() => void reply(asking, false)}>
          {t('first.decline')}
        </BigButton>
        <BigButton onclick={() => void reply(asking, true)}>{t('first.accept')}</BigButton>
      {/snippet}
    </Dialog>
  {/key}
{/if}
