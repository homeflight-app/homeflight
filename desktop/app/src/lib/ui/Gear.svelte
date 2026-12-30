<script lang="ts">
  import { t } from '../i18n';
  import Icon from './Icon.svelte';

  const { onclick }: { onclick?: () => void } = $props();
</script>

<!-- The way into Settings, at the end of a header. -->
<button type="button" aria-label={t('settings.title')} onclick={() => onclick?.()}>
  <Icon name="gear" />
</button>

<style>
  button {
    display: grid;
    flex: none;
    place-items: center;
    width: 3rem;
    height: 3rem;
    /* Into the margin, but never so far that the focus ring is cut. */
    margin-inline-end: max(-0.75rem, var(--focus-width) + 2px - var(--home-margin, var(--hf-s4)));
    color: var(--hf-ink2);
    background: none;
    border: 0;
    border-radius: 0.75rem;
    cursor: pointer;
  }

  button:hover {
    background: var(--hf-ground);
  }
</style>
