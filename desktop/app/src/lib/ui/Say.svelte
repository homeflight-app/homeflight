<script lang="ts">
  import { t } from '../i18n';
  import Icon from './Icon.svelte';

  interface Props {
    text: string;
    chip?: 'waiting' | 'your_step' | 'failed';
    small?: boolean;
  }

  const { text, chip, small = false }: Props = $props();

  const GLYPHS = { waiting: 'clock', your_step: 'target', failed: 'warning' } as const;
</script>

{#if chip}
  <p class="chip {chip}">
    <Icon name={GLYPHS[chip]} />
    {t(`chip.${chip}`)}
  </p>
{/if}
<h1 class={{ small }}>{text}</h1>

<style>
  .chip {
    --hf-icon: 1.125rem;
    display: flex;
    align-items: center;
    gap: 0.375rem;
    width: fit-content;
    max-width: calc(100% - 2 * var(--home-margin, var(--hf-s4)));
    margin: 0 var(--home-margin, var(--hf-s4)) var(--hf-s3);
    padding: 0.3125rem 0.75rem 0.3125rem 0.5rem;
    font: var(--hf-note);
    font-weight: 600;
    border-radius: var(--hf-radius-full);
  }

  .waiting {
    color: var(--hf-ink2);
    background: var(--hf-ground);
  }

  .your_step {
    color: var(--hf-sky);
    background: var(--hf-sky-tint);
  }

  .failed {
    color: var(--hf-fail);
    background: var(--hf-fail-tint);
  }

  h1 {
    margin: 0 var(--home-margin, var(--hf-s4)) var(--hf-s2);
    font: var(--hf-say);
    letter-spacing: -0.02em;
    text-wrap: balance;
  }

  h1.small {
    font: var(--hf-say2);
    letter-spacing: -0.012em;
  }

  @media (forced-colors: active) {
    .chip {
      border: 1px solid CanvasText;
    }
  }
</style>
