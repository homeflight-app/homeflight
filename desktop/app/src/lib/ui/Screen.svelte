<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    title: string;
    back?: { label: string; onclick: () => void };
    children?: Snippet;
    primary?: Snippet;
  }

  const { title, back, children, primary }: Props = $props();
</script>

<div class="screen">
  <header class="header">
    {#if back}
      <button class="back" type="button" onclick={back.onclick}>{back.label}</button>
    {/if}
    <h1>{title}</h1>
  </header>
  <div class="body">
    {@render children?.()}
  </div>
  {#if primary}
    <footer class="primary">
      {@render primary()}
    </footer>
  {/if}
</div>

<style>
  .screen {
    display: flex;
    flex-direction: column;
    gap: var(--hf-s5);
    max-width: 35rem;
    margin: 0 auto;
    padding: var(--hf-s5) var(--hf-s4);
  }

  .header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--hf-s3);
  }

  h1 {
    flex: 1 1 8rem;
    margin: 0;
    min-width: 0;
    font: var(--hf-say);
    letter-spacing: -0.02em;
  }

  .back {
    flex: none;
    max-width: 100%;
    min-height: 3rem;
    padding: var(--hf-s2) var(--hf-s3);
    font: var(--hf-button);
    color: var(--hf-sky);
    background: none;
    border: 0;
    border-radius: var(--hf-radius-s);
    cursor: pointer;
  }

  .body {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--hf-s3);
  }

  .primary {
    display: flex;
    flex-direction: column;
    gap: var(--hf-s2);
  }
</style>
