<script lang="ts">
  import type { Destination } from '../../lib/api/types';
  import Icon from '../../lib/ui/Icon.svelte';

  /** A device's glyph, or a person's initial, in a circle. */
  const { destination }: { destination: Destination } = $props();
</script>

{#if destination.kind === 'person'}
  <!-- Drawn by the style: as text it would be part of the row's name. -->
  <span
    class="glyph person"
    aria-hidden="true"
    data-letter={[...destination.name][0]?.toLocaleUpperCase()}
  ></span>
{:else}
  <span class="glyph">
    <Icon
      name={destination.platform === 5 || destination.platform === 7
        ? 'tablet'
        : destination.platform === 4 || destination.platform === 6
          ? 'phone'
          : 'computer'}
    />
  </span>
{/if}

<style>
  .glyph {
    --hf-icon: 1.25rem;
    display: grid;
    flex: none;
    place-items: center;
    width: 2.25rem;
    height: 2.25rem;
    color: var(--hf-sky);
    background: var(--hf-sky-tint);
    border-radius: 50%;
  }

  .person {
    font-weight: 600;
    color: var(--hf-land);
    background: var(--hf-land-tint);
  }

  .person::before {
    content: attr(data-letter);
  }

  @media (max-width: 20rem) {
    .glyph {
      display: none;
    }
  }

  @media (forced-colors: active) {
    .glyph {
      border: 1px solid CanvasText;
    }
  }
</style>
