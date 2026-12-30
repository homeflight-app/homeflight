<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    label?: string;
    /** Said under the block. */
    foot?: string;
    children: Snippet;
  }

  const { label, foot, children }: Props = $props();
</script>

<section aria-label={label}>
  {#if label}
    <h2>{label}</h2>
  {/if}
  <div>{@render children()}</div>
  {#if foot}
    <p>{foot}</p>
  {/if}
</section>

<style>
  section {
    margin-top: var(--hf-s3);
  }

  h2,
  p {
    margin: 0 var(--hf-s4) var(--hf-s2);
    font: var(--hf-note);
    color: var(--hf-ink2);
  }

  h2 {
    margin-top: var(--hf-s5);
    font-weight: 600;
  }

  p {
    margin-block: var(--hf-s2) 0;
  }

  /* One block: the rows lie on it, a hairline between two. */
  div {
    display: flex;
    flex-direction: column;
    margin: 0 var(--hf-s4);
    background: var(--hf-row);
    border-radius: 1rem;
  }

  div > :global(*) {
    position: relative;
  }

  div > :global(* + *)::before {
    position: absolute;
    top: -1px;
    right: 0.875rem;
    left: 0.875rem;
    border-top: 1px solid var(--hf-line);
    content: '';
  }

  div > :global(* + *) {
    margin-top: 1px;
  }

  div :global(.row) {
    background: transparent;
    border-radius: 1rem;
  }

  @media (forced-colors: active) {
    div {
      border: 1px solid CanvasText;
    }
  }
</style>
