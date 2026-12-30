<script lang="ts">
  import { api } from '../../lib/api';
  import type { Destination } from '../../lib/api/types';
  import { t } from '../../lib/i18n';
  import BigButton from '../../lib/ui/BigButton.svelte';
  import Row from '../../lib/ui/Row.svelte';

  /** Someone who ended the relation: greyed, never a target, and only "Remove". */
  const { destination }: { destination: Destination } = $props();
</script>

<div class="ended">
  <Row title={destination.name} detail={t('plan.blocked_revoked', { name: destination.name })}>
    {#snippet trailing()}
      <BigButton
        variant="plain"
        aria-label={`${t('settings.remove_this')} ${destination.name}`}
        onclick={() => void api.removeDestination(destination.id)}
      >
        {t('settings.remove_this')}
      </BigButton>
    {/snippet}
  </Row>
</div>

<style>
  /* The word of a quiet button ends where the rows do: its padding comes out of the margin. */
  .ended :global(.trailing) {
    margin-inline-end: calc(-1 * var(--hf-quiet-pad));
  }

  .ended :global(.title) {
    color: var(--hf-ink2);
  }
</style>
