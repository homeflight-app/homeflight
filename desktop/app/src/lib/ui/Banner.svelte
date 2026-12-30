<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';

  interface Props {
    tone?: 'info' | 'warn' | 'error';
    children: Snippet;
  }

  const { tone = 'info', children }: Props = $props();
</script>

<div class="banner {tone}" role={tone === 'error' ? 'alert' : 'status'}>
  {#if tone !== 'info'}
    <Icon name="warning" />
  {/if}
  <span class="message">{@render children()}</span>
</div>

<style>
  .banner {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-3);
    font-size: var(--text-body);
    border: 1px solid transparent;
    border-radius: var(--hf-radius-button);
  }

  .info {
    color: var(--info-text);
    background: var(--info-bg);
  }

  .warn {
    color: var(--warn-text);
    background: var(--warn-bg);
  }

  .error {
    color: var(--error-text);
    background: var(--error-bg);
  }

  @media (forced-colors: active) {
    .banner {
      border-color: CanvasText;
    }
  }

  .message {
    flex: 1;
    min-width: 0;
  }
</style>
