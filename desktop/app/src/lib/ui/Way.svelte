<script lang="ts">
  import type { Direction } from '../api/types';
  import Icon from './Icon.svelte';

  /** The badge on the corner of a thumbnail: down, received; up, sent. The words beside it say it too. */
  const { way }: { way: Direction } = $props();
</script>

<span class="way {way}" aria-hidden="true">
  <Icon name={way === 'sent' ? 'up' : 'down'} />
</span>

<style>
  /* `--way-ring` is the colour of what lies behind: it cuts the badge out of the picture. */
  .way {
    --hf-icon: 72%;
    position: absolute;
    right: -0.3125rem;
    bottom: -0.3125rem;
    display: grid;
    place-items: center;
    width: var(--way-size, 1.375rem);
    height: var(--way-size, 1.375rem);
    color: var(--hf-on-sky);
    border: 2px solid var(--way-ring, var(--hf-paper));
    border-radius: var(--hf-radius-full);
  }

  .way :global(svg) {
    stroke-width: 3;
  }

  .sent {
    background: var(--hf-sky);
  }

  .received {
    background: var(--hf-land);
  }
</style>
