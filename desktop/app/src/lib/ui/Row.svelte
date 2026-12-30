<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon, { type IconName } from './Icon.svelte';

  interface Props {
    title: string;
    detail?: string;
    icon?: IconName;
    /** A glyph or an initial, in a circle before the text. */
    leading?: Snippet;
    /** What is set, at the end of the row. */
    value?: string;
    /** A row that does something, in place of one that shows something. */
    link?: boolean;
    trailing?: Snippet;
    onclick?: () => void;
    /** The whole row is the label of its switch or its radio. */
    toggles?: boolean;
    /** Of a row that opens what is under it. */
    expanded?: boolean;
  }

  const {
    title,
    detail,
    icon,
    leading,
    value,
    link = false,
    trailing,
    onclick,
    toggles,
    expanded,
  }: Props = $props();
</script>

{#snippet inner()}
  {#if leading}
    {@render leading()}
  {:else if icon}
    <Icon name={icon} />
  {/if}
  <span class="text">
    <span class="title">{title}</span>
    {#if detail}
      <span class="detail">{detail}</span>
    {/if}
  </span>
  {#if value !== undefined || trailing}
    <span class="trailing">
      {#if value !== undefined}
        <span class="value">{value}</span>
      {/if}
      {@render trailing?.()}
    </span>
  {/if}
{/snippet}

{#if onclick}
  <button class={['row', { link }]} type="button" aria-expanded={expanded} {onclick}>
    {@render inner()}
  </button>
{:else}
  <svelte:element this={toggles ? 'label' : 'div'} class="row">{@render inner()}</svelte:element>
{/if}

<style>
  /* Alone it is a block; in a group of settings the group draws the block. */
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--hf-s3);
    width: 100%;
    min-height: 3.5rem;
    padding: var(--hf-s2) 0.875rem;
    font: var(--hf-body);
    color: var(--hf-ink);
    text-align: start;
    background: var(--hf-row);
    border: 0;
    border-radius: 1rem;
  }

  label.row,
  button.row {
    cursor: pointer;
  }

  label.row:hover .title,
  button.row:hover .title {
    color: var(--hf-sky);
  }

  .row > :global(.icon) {
    color: var(--hf-ink2);
  }

  .title {
    font-weight: 500;
  }

  .link,
  .link > :global(.icon) {
    color: var(--hf-sky);
  }

  .link .title {
    font-weight: 600;
  }

  .text {
    display: flex;
    flex: 1 1 8rem;
    flex-direction: column;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  /* A short title leaves the rest of the line to what is set. */
  .row:has(.value) > .text {
    flex: 1 0 auto;
    max-width: 100%;
  }

  /* A lone arrow stays beside the text, however large. */
  .row:has(> .trailing > :global(svg:only-child)) > .text {
    flex-basis: 0;
  }

  /* And the text stays beside its glyph: "+" with "Add". */
  .row:has(> :global(.icon)) > .text {
    flex-basis: 0;
  }

  /* Room for the longest word beside the arrow. */
  @media (max-width: 20rem) {
    .row {
      gap: var(--hf-s1);
      padding-inline: var(--hf-s2) var(--hf-s1);
    }
  }

  .detail {
    font: var(--hf-note);
    color: var(--hf-ink2);
  }

  .trailing {
    display: inline-flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: var(--hf-s2);
    max-width: 100%;
    margin-inline-start: auto;
    color: var(--hf-ink2);
  }

  /* The arrow stays beside what is set. */
  .trailing:has(> .value) {
    flex-wrap: nowrap;
  }

  [aria-expanded='true'] > .trailing > :global(svg) {
    transform: rotate(90deg);
  }

  .value {
    min-width: 0;
    text-align: end;
    overflow-wrap: anywhere;
  }

  /* The native checkbox as a 51 x 31 switch: off, an outline; on, filled. */
  .trailing :global(input[type='checkbox']) {
    position: relative;
    flex: none;
    width: 3.1875rem;
    height: 1.9375rem;
    margin: 0;
    appearance: none;
    background: transparent;
    border: 2px solid var(--hf-edge);
    border-radius: var(--hf-radius-full);
    cursor: pointer;
    transition:
      background-color var(--hf-quick) ease,
      border-color var(--hf-quick) ease;
  }

  .trailing :global(input[type='checkbox']::before) {
    position: absolute;
    top: 0.25rem;
    left: 0.25rem;
    width: 1.1875rem;
    height: 1.1875rem;
    content: '';
    background: var(--hf-edge);
    border-radius: 50%;
    transition: all var(--hf-move) ease-out;
  }

  .trailing :global(input[type='checkbox']:checked) {
    background: var(--hf-sky);
    border-color: var(--hf-sky);
  }

  .trailing :global(input[type='checkbox']:checked::before) {
    top: 0.0625rem;
    left: 0.0625rem;
    width: 1.5625rem;
    height: 1.5625rem;
    background: var(--hf-on-sky);
    transform: translateX(1.25rem);
  }

  .trailing :global(input[type='checkbox']:disabled) {
    opacity: 0.4;
    cursor: default;
  }

  @media (forced-colors: active) {
    .trailing :global(input[type='checkbox']) {
      appearance: auto;
    }
  }
</style>
