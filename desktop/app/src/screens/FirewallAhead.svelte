<script lang="ts">
  import { api } from '../lib/api';
  import { t } from '../lib/i18n';
</script>

<!-- Windows only: said on the pages for adding, before the engine listens and Windows asks. -->
{#await api.firewallState?.() then state}
  {#if state === 'none'}
    <p>{t('firewall.ahead')}</p>
  {/if}
{:catch}
  <!-- Nothing is known, so nothing is said. -->
{/await}

<style>
  p {
    margin: var(--hf-s4) var(--hf-s4) 0;
    font: var(--hf-note);
    color: var(--hf-ink2);
  }
</style>
