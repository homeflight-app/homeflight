<script lang="ts">
  import { t } from '../../lib/i18n';
  import { failed, relay, trying } from '../../lib/relay.svelte';
</script>

<!-- There before what it says, or a screen reader may not say it. -->
<p class={{ failed: failed() }} aria-live="polite">
  {trying() || failed() ? t(relay.said) : ''}
</p>

<style>
  p {
    margin: 0 var(--home-margin, var(--hf-s4));
    font: var(--hf-note);
    color: var(--hf-ink2);
  }

  p:not(:empty) {
    padding: var(--hf-s1) 0 var(--hf-s2);
  }

  .failed {
    color: var(--hf-fail);
  }
</style>
