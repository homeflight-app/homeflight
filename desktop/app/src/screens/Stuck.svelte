<script lang="ts">
  // The app cannot open its own data: its key is lost or damaged, it does not understand them, a newer
  // version wrote them, or the disk does not let it.
  import { api } from '../lib/api';
  import { t } from '../lib/i18n';
  import BigButton from '../lib/ui/BigButton.svelte';
  import Dialog from '../lib/ui/Dialog.svelte';
  import Screen from '../lib/ui/Screen.svelte';

  interface Props {
    why: 'lost' | 'unknown' | 'newer' | null;
    onretry: () => void;
  }

  const { why, onretry }: Props = $props();
  const lost = $derived(why === 'lost');
  /** Nothing else can be done with them. */
  const over = $derived(lost || why === 'unknown');
  let asking = $state(false);
  let failed = $state(false);

  async function startOver(): Promise<void> {
    asking = failed = false;
    try {
      await api.startOver();
    } catch {
      failed = true;
      return;
    }
    onretry();
  }
</script>

<Screen title={t(lost ? 'lostkey.title' : 'app.name')}>
  {#if why === 'newer'}
    <p>{t('plan.blocked_update', { name: t('flight.this_computer') })}</p>
  {:else}
    <p>{t(lost ? 'lostkey.text' : 'lostkey.unreadable')}</p>
  {/if}
  {#if failed}
    <p role="alert">{t('first.failed')}</p>
  {/if}
  {#snippet primary()}
    <BigButton onclick={() => (over ? (asking = true) : onretry())}>
      {t(over ? 'lostkey.again' : 'confirm.try_again')}
    </BigButton>
  {/snippet}
</Screen>

{#if asking}
  <Dialog
    question
    title={t('lostkey.again')}
    text={t(lost ? 'lostkey.text' : 'lostkey.again_text')}
    onclose={() => (asking = false)}
  >
    {#snippet buttons()}
      <BigButton variant="danger" onclick={() => void startOver()}>{t('lostkey.again')}</BigButton>
      <BigButton variant="plain" onclick={() => (asking = false)}>{t('common.cancel')}</BigButton>
    {/snippet}
  </Dialog>
{/if}
