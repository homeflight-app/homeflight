<script lang="ts">
  import { api } from '../../lib/api';
  import { t } from '../../lib/i18n';
  import BigButton from '../../lib/ui/BigButton.svelte';
  import Icon from '../../lib/ui/Icon.svelte';
  import ClearDialog from './ClearDialog.svelte';

  let asking = $state(false);
</script>

<div class="clear">
  <BigButton variant="soft" onclick={() => (asking = true)}>
    <Icon name="trash" />{t('history.clear')}
  </BigButton>
</div>

{#if asking}
  <ClearDialog onyes={() => api.clearHistory()} onclose={() => (asking = false)} />
{/if}

<style>
  .clear {
    display: flex;
    justify-content: center;
    margin: var(--hf-s5) var(--home-margin, var(--hf-s4)) 0;
  }
</style>
