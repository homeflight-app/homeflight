<script lang="ts">
  import type { Direction } from '../api/types';
  import Icon from './Icon.svelte';
  import Way from './Way.svelte';

  interface Props {
    glyph: 'image' | 'video' | 'doc' | 'link' | 'text';
    title: string;
    /** The badge on the square; a screen reader is not told of it. */
    way?: Direction;
    /** What the second line begins with, a little stronger. */
    word?: string;
    sub?: string;
    time?: string;
    action?: { label: string; onclick: () => void };
    onclick?: () => void;
    /** What a click on the row does, for screen readers. */
    label?: string;
    /** The first takes the square of the glyph; up to four more show from 700 wide. */
    pictures?: Promise<string | null>[];
  }

  const {
    glyph,
    title,
    way,
    word,
    sub,
    time,
    action,
    onclick,
    label,
    pictures = [],
  }: Props = $props();

  const merged = $derived([title, word, sub, time].filter(Boolean).join(', '));
  const name = $derived(label ? `${merged}, ${label}` : merged);
</script>

{#snippet square()}
  <span class="square">
    {#await pictures[0]}
      <Icon name={glyph} />
    {:then src}
      {#if src}
        <img {src} alt="" />
      {:else}
        <Icon name={glyph} />
      {/if}
    {/await}
    {#if way}<Way {way} />{/if}
  </span>
{/snippet}

{#snippet inner()}
  {@render square()}
  <span class="text">
    <span class="title">{title}</span>
    {#if word || sub || time}
      <span class="sub">
        {#if word}<span class="word">{word}</span>{/if}
        {[word && '·', sub].filter(Boolean).join(' ')}
        {#if time}{word || sub ? '· ' : ''}<span class="time">{time}</span>{/if}
      </span>
    {/if}
  </span>
{/snippet}

{#snippet end()}
  <span class="end">
    {#if pictures.length > 1}
      <span class="more" aria-hidden="true">
        {#each pictures.slice(1) as more, index (index)}
          {#await more then src}
            {#if src}<img {src} alt="" />{/if}
          {/await}
        {/each}
      </span>
    {/if}
  </span>
{/snippet}

{#if action}
  <!-- Two buttons side by side: the row's own one is stretched under the other. -->
  <div class="item clickable" role="group" aria-label={title}>
    <button class="row" type="button" aria-label={name} {onclick}>{@render inner()}</button>
    <button class="action" type="button" onclick={action.onclick}>{action.label}</button>
  </div>
{:else if onclick}
  <button class="item clickable" type="button" aria-label={name} {onclick}>
    {@render inner()}
    {@render end()}
  </button>
{:else}
  <div class="item" role="group" aria-label={merged}>
    {@render inner()}
    {@render end()}
  </div>
{/if}

<style>
  .item {
    position: relative;
    display: grid;
    grid-template-columns: 2.75rem minmax(0, 1fr) auto;
    gap: var(--hf-s3);
    align-items: center;
    width: 100%;
    min-height: 3.75rem;
    padding: var(--hf-s2) var(--home-margin, var(--hf-s4));
    font: var(--hf-body);
    color: var(--hf-ink);
    text-align: start;
    background: none;
    border: 0;
  }

  .row {
    grid-column: 1 / 3;
    display: grid;
    grid-template-columns: subgrid;
    align-items: center;
    padding: 0;
    font: inherit;
    color: inherit;
    text-align: start;
    background: none;
    border: 0;
  }

  .row::after {
    content: '';
    position: absolute;
    inset: 0;
  }

  .clickable,
  .row {
    cursor: pointer;
  }

  .clickable {
    transition: background-color var(--hf-quick) ease;
  }

  .clickable:hover {
    background: var(--hf-ground);
  }

  .clickable:hover .square {
    --way-ring: var(--hf-ground);
    background: var(--hf-paper);
  }

  /* The row goes from edge to edge: keep the ring inside. */
  button.item:focus-visible {
    outline-offset: -3px;
  }

  .row:focus-visible {
    outline: none;
  }

  .row:focus-visible::after {
    outline: var(--focus-width) solid var(--focus);
    outline-offset: -3px;
  }

  .square {
    position: relative;
    display: grid;
    place-items: center;
    width: 2.75rem;
    height: 2.75rem;
    color: var(--hf-ink2);
    background: var(--hf-ground);
    border-radius: var(--hf-radius-s);
  }

  img {
    width: 2.75rem;
    height: 2.75rem;
    object-fit: cover;
    border-radius: var(--hf-radius-s);
  }

  .text {
    display: flex;
    flex-direction: column;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .title {
    font: var(--hf-row-font);
  }

  .sub {
    font: var(--hf-note);
    color: var(--hf-ink2);
  }

  /* Never broken: in a narrow window what follows it goes to the next line. */
  .word {
    font-weight: 600;
    white-space: nowrap;
  }

  .time {
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }

  .end {
    display: flex;
    align-items: center;
    gap: var(--hf-s3);
  }

  .more {
    display: none;
    gap: 0.375rem;
  }

  .action {
    position: relative;
    min-width: 3rem;
    min-height: 3rem;
    padding: 0 var(--hf-s2);
    margin-inline-end: calc(-1 * var(--hf-s2));
    font: var(--hf-button);
    color: var(--hf-sky);
    background: none;
    border: 0;
    border-radius: var(--hf-radius-s);
    cursor: pointer;
  }

  .action:hover {
    background: var(--hf-sky-tint);
  }

  /* A long row: a hairline leads the eye from the title to the margin, except after a day's last. */
  @media (min-width: 700px) {
    .item {
      min-height: 4rem;
    }

    .item:not(:last-child)::before {
      content: '';
      position: absolute;
      bottom: 0;
      inset-inline: calc(var(--home-margin, var(--hf-s4)) + 2.75rem + var(--hf-s3))
        var(--home-margin, var(--hf-s4));
      border-bottom: 1px solid var(--hf-line);
    }

    .clickable:hover::before {
      opacity: 0;
    }

    .more {
      display: flex;
    }
  }

  @media (max-width: 20rem) {
    .item {
      grid-template-columns: minmax(0, 1fr);
      justify-items: start;
    }

    .row {
      grid-column: auto;
    }
  }
</style>
