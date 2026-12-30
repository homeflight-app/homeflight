<script lang="ts">
  import { api } from '../../lib/api';
  import { t } from '../../lib/i18n';
  import Row from '../../lib/ui/Row.svelte';
  import Failed from './Failed.svelte';
  import Group from './Group.svelte';

  let failed = $state(false);

  /** Windows' own page: only there, and by an administrator, is it changed. */
  async function open(): Promise<void> {
    failed = false;
    await api.openFirewall?.().catch(() => (failed = true));
  }
</script>

<!-- Read once, when the page opens. -->
{#await api.firewallState?.() then state}
  {#if state === 'blocked'}
    <Group>
      <Row title={t('firewall.blocked')} detail={t('firewall.blocked_text')} />
      <Row title={t('firewall.open')} link onclick={() => void open()} />
    </Group>
    {#if failed}
      <Failed />
    {/if}
  {/if}
{:catch}
  <!-- Nothing is known, so nothing is said. -->
{/await}
