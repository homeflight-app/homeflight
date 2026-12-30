<script lang="ts">
  import type { Direction } from '../api/types';
  import { t } from '../i18n';
  import BigButton from './BigButton.svelte';
  import Dialog from './Dialog.svelte';
  import Icon from './Icon.svelte';
  import Way from './Way.svelte';

  interface Props {
    glyph: 'image' | 'video' | 'doc' | 'link' | 'text';
    picture?: Promise<string | null>;
    title: string;
    way: Direction;
    /** Received or sent, before the state and the time. */
    word?: string;
    /** The state and the time. */
    when: string;
    /** A whole text or a link's host, as it is. */
    content?: string;
    /** What happened, or why nothing opens. */
    note?: string;
    oncopy?: () => void;
    /** It has just been copied. */
    copied?: boolean;
    onretry?: () => void;
    oncancel?: () => void;
    onclose: () => void;
  }

  const {
    glyph,
    picture,
    title,
    way,
    word,
    when,
    content,
    note,
    oncopy,
    copied = false,
    onretry,
    oncancel,
    onclose,
  }: Props = $props();
</script>

<div class="item-sheet">
  <Dialog {title} {onclose}>
    {#snippet buttons()}
      <!-- A text is what one came for: no square above it. -->
      {#if glyph !== 'text'}
        <span class="thumb">
          {#await picture}
            <Icon name={glyph} />
          {:then src}
            {#if src}
              <img {src} alt="" />
            {:else}
              <Icon name={glyph} />
            {/if}
          {/await}
          <Way {way} />
        </span>
      {/if}
      <p class="when">
        {#if word}<span class="word">{word}</span> ·{/if}
        {when}
      </p>
      {#if content}
        <p class="content">{content}</p>
      {/if}
      {#if note}
        <p class="said" role="status">{note}</p>
      {/if}
      {#if oncopy}
        <BigButton onclick={oncopy}>{t(copied ? 'received.copied' : 'received.copy')}</BigButton>
        <p class="hidden" role="status">{copied ? t('received.copied') : ''}</p>
      {/if}
      {#if onretry}
        <BigButton onclick={onretry}>{t('fail.retry')}</BigButton>
      {/if}
      {#if oncancel}
        <BigButton variant="plain" onclick={oncancel}>{t('common.cancel')}</BigButton>
      {/if}
      <BigButton variant="plain" onclick={onclose}>{t('common.close')}</BigButton>
    {/snippet}
  </Dialog>
</div>

<style>
  /* The dialog's own parts, stacked and centred, with the picture above the title. */
  .item-sheet :global(dialog[open]) {
    display: flex;
    flex-direction: column;
    gap: var(--hf-s2);
    width: min(27.5rem, calc(100% - 2rem));
    text-align: center;
    background: var(--hf-row);
    border: 1px solid var(--hf-line);
    border-radius: 1.375rem;
  }

  .item-sheet :global(h2) {
    margin: 0;
    font: var(--hf-say2);
    overflow-wrap: anywhere;
  }

  .item-sheet :global(.buttons) {
    display: contents;
  }

  /* 20 between the last thing read and the first button. */
  .item-sheet :global(.big-button:first-of-type) {
    margin-top: var(--hf-s3);
  }

  .thumb {
    --hf-icon: 3.25rem;
    --way-ring: var(--hf-row);
    --way-size: 2.25rem;
    position: relative;
    order: -1;
    display: grid;
    flex: none;
    place-items: center;
    align-self: center;
    width: 7.5rem;
    height: 7.5rem;
    color: var(--hf-ink2);
    background: var(--hf-row-tile);
    border-radius: var(--hf-radius-m);
  }

  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    border-radius: var(--hf-radius-m);
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  .when {
    color: var(--hf-ink2);
  }

  .word {
    font-weight: 600;
    white-space: nowrap;
  }

  .content {
    padding: var(--hf-s3);
    text-align: start;
    white-space: pre-wrap;
    background: var(--hf-row-tile);
    border-radius: var(--hf-radius-s);
  }
</style>
