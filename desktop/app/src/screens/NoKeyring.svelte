<script lang="ts">
  import { t } from '../lib/i18n';
  import BigButton from '../lib/ui/BigButton.svelte';
  import Screen from '../lib/ui/Screen.svelte';

  interface Props {
    /** There is one, but it is closed or refuses this app. */
    locked?: boolean;
    onretry?: () => void;
  }

  const { locked = false, onretry }: Props = $props();

  const os = navigator.platform;
  const own = /Mac/i.test(os) ? 'mac' : /Win/i.test(os) ? 'windows' : 'locked';
</script>

<Screen title={t('app.name')}>
  <p>{t(locked ? `nokeyring.${own}` : 'nokeyring.text')}</p>
  {#snippet primary()}
    <BigButton onclick={() => onretry?.()}>{t('nokeyring.retry')}</BigButton>
  {/snippet}
</Screen>
