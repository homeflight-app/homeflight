<script lang="ts">
  import { t } from '../i18n';
  import { find } from './pictures';

  interface Props {
    emoji: string;
    large?: boolean;
  }

  const { emoji, large = false }: Props = $props();

  const picture = $derived(find(emoji));
</script>

<span class={['picture', { large }]}>
  {#if picture}
    <svg viewBox="0 0 240 240" aria-hidden="true" focusable="false">
      <path d={picture.d} />
    </svg>
    <span class="word">{t(`picture.${picture.index}`)}</span>
  {:else}
    <span class="unknown">{emoji}</span>
  {/if}
</span>

<style>
  .picture {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: var(--hf-s1);
    min-width: 0;
    padding: 0.875rem 0.25rem 0.75rem;
    background: var(--hf-ground);
    border-radius: var(--hf-radius-m);
  }

  svg {
    width: 3.25rem;
    height: 3.25rem;
    fill: var(--hf-sky);
  }

  .word {
    max-width: 100%;
    font-size: 0.9375rem;
    font-weight: 600;
    line-height: 1.25;
    text-align: center;
  }

  .unknown {
    font-size: 2rem;
    line-height: 3rem;
  }

  .large {
    gap: var(--hf-s2);
    padding: 1.375rem 0 1.125rem;
  }

  .large svg {
    width: 4.75rem;
    height: 4.75rem;
  }

  .large .word {
    font-size: 1.125rem;
  }

  /* On the sheet and in a wide window there is room for more. */
  @media (min-width: 700px) {
    .picture:not(.large) {
      padding: 1.25rem 0 1rem;
    }

    .picture:not(.large) svg {
      width: 4rem;
      height: 4rem;
    }
  }

  @media (forced-colors: active) {
    svg {
      fill: CanvasText;
    }
  }
</style>
