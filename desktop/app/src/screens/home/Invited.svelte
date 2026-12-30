<script lang="ts">
  import { t } from '../../lib/i18n';
  import BigButton from '../../lib/ui/BigButton.svelte';

  const { onclick }: { onclick?: () => void } = $props();
</script>

<div>
  <BigButton variant="plain" {onclick}>{t('invite.them')}</BigButton>
</div>

<style>
  /* Its text starts where the title does. */
  div {
    --hf-quiet-pad: var(--home-quiet-pad);
    margin: var(--hf-s3) calc(var(--home-margin) - var(--hf-quiet-pad)) 0;
  }
</style>
