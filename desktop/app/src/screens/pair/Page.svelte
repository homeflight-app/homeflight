<script lang="ts">
  import type { Snippet } from 'svelte';
  import { t } from '../../lib/i18n';
  import { deaf } from '../../lib/ui/deaf';
  import Icon from '../../lib/ui/Icon.svelte';

  interface Props {
    /** The arrow, and Escape. */
    onback?: () => void;
    children: Snippet;
    /** What stays at the foot. */
    pin?: Snippet;
    /** The foot comes, or changes, under the finger: at each new value it is deaf at first. */
    sudden?: string;
  }

  const { onback, children, pin, sudden }: Props = $props();

  function key(event: KeyboardEvent): void {
    if (event.key !== 'Escape' || event.defaultPrevented || !onback) return;
    event.preventDefault();
    onback();
  }
</script>

<svelte:window onkeydown={key} />

<main class="page pair">
  {#if onback}
    <button class="back" type="button" aria-label={t('common.back')} onclick={onback}>
      <Icon name="back" />
    </button>
  {/if}
  {@render children()}
  {#if pin}
    {#key sudden}
      <div class="pin" {@attach sudden !== undefined && deaf}>{@render pin()}</div>
    {/key}
  {/if}
</main>

<style>
  .pair {
    padding-top: max(var(--hf-s1), var(--focus-width) + 2px);
  }

  .pair:not(:has(> .back)) {
    padding-top: 3.5rem;
  }

  .pair :global(h1) {
    margin: 0 var(--hf-s4) 0.625rem;
    font: 700 var(--hf-title)/1.9375rem var(--font);
    letter-spacing: -0.016em;
    text-wrap: balance;
  }

  .pair :global(.sub) {
    margin: 0 var(--hf-s4) 0.375rem;
    font-size: 1.0625rem;
    line-height: 1.4375rem;
    color: var(--hf-ink2);
  }

  .pair :global(.centre) {
    text-align: center;
  }

  /* Black on white in both themes: cameras need it. */
  .pair :global(.qr) {
    flex: none;
    width: min(14.75rem, 100% - 2 * var(--hf-s4));
    aspect-ratio: 1;
    margin: 1rem auto 1.125rem;
    padding: 1rem;
    background: #fff;
    border: 1px solid var(--hf-line);
    border-radius: 0.875rem;
  }

  .pair :global(.qr svg) {
    display: block;
    width: 100%;
    height: 100%;
  }

  .pair :global(.nine) {
    margin: 0.125rem var(--hf-s4) 0.625rem;
    font: 700 2.25rem/2.75rem var(--font);
    font-variant-numeric: tabular-nums;
    letter-spacing: 0.02em;
    text-align: center;
  }

  .pair :global(.field) {
    width: calc(100% - 2 * var(--hf-s4));
    min-height: 4.25rem;
    margin: 1.125rem var(--hf-s4) 0.75rem;
    padding: var(--hf-s2) 0.875rem;
    font: 700 1.875rem/2.25rem var(--font);
    font-variant-numeric: tabular-nums;
    color: var(--hf-ink);
    text-align: center;
    background: var(--hf-paper);
    border: 1px solid var(--hf-edge);
    border-radius: var(--hf-radius-s);
  }

  .pair :global(.field::placeholder) {
    color: var(--hf-ink2);
    opacity: 1;
  }

  .pair :global(.error) {
    font-weight: 600;
    color: var(--hf-fail);
  }

  .pair :global(.banner) {
    display: flex;
    align-items: center;
    gap: var(--hf-s3);
    margin: 0.875rem var(--hf-s4) var(--hf-s1);
    padding: var(--hf-s3);
    background: var(--hf-ground);
    border-radius: 0.875rem;
  }

  .pair :global(.banner.ok) {
    color: var(--hf-land);
    background: var(--hf-land-tint);
  }

  .pair :global(.waiting) {
    padding: 1.625rem 0 0.875rem;
  }

  .pair :global(.waiting > .icon) {
    --hf-icon: 3.5rem;
    display: block;
    margin: 0 var(--hf-s4) 1rem;
    color: var(--hf-sky);
  }
</style>
