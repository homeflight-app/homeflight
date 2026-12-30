<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';

  interface Props extends HTMLButtonAttributes {
    variant?: 'primary' | 'plain' | 'danger' | 'soft';
    children: Snippet;
  }

  const { variant = 'primary', type = 'button', children, ...rest }: Props = $props();
</script>

<button class="big-button {variant}" {type} {...rest}>
  {@render children()}
</button>

<style>
  /* Filled for `primary` and `danger` (no button is red), quiet for `plain`, a small capsule for `soft`. */
  .big-button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--hf-s2);
    max-width: 100%;
    min-width: 3rem;
    min-height: 3.25rem;
    padding: 0.375rem var(--hf-quiet-pad);
    font: var(--hf-button);
    border: 1px solid transparent;
    border-radius: var(--hf-radius-button);
    cursor: pointer;
    transition:
      background-color var(--hf-quick) ease,
      filter var(--hf-quick) ease;
  }

  .primary,
  .danger {
    color: var(--hf-on-sky);
    background: var(--hf-sky);
  }

  .plain {
    color: var(--hf-sky);
    background: none;
  }

  .primary:hover:enabled,
  .danger:hover:enabled {
    filter: brightness(1.12);
  }

  .soft {
    --hf-icon: 1rem;
    min-height: 2rem;
    padding: 0.25rem min(0.875rem, var(--hf-quiet-pad));
    font: var(--hf-note);
    font-weight: 500;
    color: var(--hf-ink2);
    background: var(--hf-ground);
    border-radius: 1.375rem;
  }

  @media (pointer: coarse) {
    .soft {
      min-height: 2.75rem;
    }
  }

  .soft:hover:enabled,
  .plain:hover:enabled {
    background: var(--hf-sky-tint);
  }

  .big-button:disabled {
    opacity: 0.4;
    cursor: default;
  }
</style>
