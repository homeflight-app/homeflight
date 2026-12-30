<script lang="ts">
  import { t } from '../../lib/i18n';
  import BigButton from '../../lib/ui/BigButton.svelte';
  import Dialog from '../../lib/ui/Dialog.svelte';

  interface Props {
    /** Clears; the dialog stays, and says so, when it fails. */
    onyes: () => Promise<unknown>;
    onclose: () => void;
  }

  const { onyes, onclose }: Props = $props();
  let failed = $state(false);
  let busy = false;

  async function yes(): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await onyes();
      onclose();
    } catch {
      failed = true;
    }
    busy = false;
  }
</script>

<Dialog
  question
  title={t('history.clear_title')}
  text={t(failed ? 'first.failed' : 'history.clear_text')}
  {onclose}
>
  {#snippet buttons()}
    <BigButton variant="danger" onclick={() => void yes()}>{t('history.clear_yes')}</BigButton>
    <BigButton variant="plain" onclick={onclose}>{t('common.cancel')}</BigButton>
  {/snippet}
</Dialog>
