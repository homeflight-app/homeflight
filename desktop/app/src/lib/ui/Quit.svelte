<script lang="ts">
  import { t } from '../i18n';
  import { quit } from '../sending.svelte';
  import BigButton from './BigButton.svelte';
  import Dialog from './Dialog.svelte';

  interface Props {
    onclose: () => void;
  }

  const { onclose }: Props = $props();
</script>

<!-- The one question of every way to quit: Settings, the tray and the menu. -->
<Dialog question title={t('settings.quit_title')} text={t('settings.quit_text')} {onclose}>
  {#snippet buttons()}
    <BigButton onclick={() => void quit()}>
      {t('settings.quit')}
    </BigButton>
    <BigButton variant="plain" onclick={onclose}>
      {t('common.cancel')}
    </BigButton>
  {/snippet}
</Dialog>
