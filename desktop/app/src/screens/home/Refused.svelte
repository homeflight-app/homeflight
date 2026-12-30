<script lang="ts">
  import { t } from '../../lib/i18n';
  import { stores } from '../../lib/stores.svelte';
</script>

<!-- Nothing arrives, and its senders only see that it waits. No icon: large letters need the width. -->
{#if stores.refused}
  <p role="alert">{t('home.downloads_refused')}</p>
{/if}

<style>
  p {
    margin: 0 var(--home-margin) var(--hf-s3);
    padding: var(--hf-s2) var(--hf-s2);
    color: var(--error-text);
    background: var(--error-bg);
    border-radius: var(--hf-radius-s);
  }
</style>
