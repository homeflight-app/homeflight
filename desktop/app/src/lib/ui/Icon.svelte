<script module lang="ts">
  export type IconName =
    | 'computer'
    | 'laptop'
    | 'phone'
    | 'tablet'
    | 'target'
    | 'person'
    | 'folder'
    | 'check'
    | 'clock'
    | 'warning'
    | 'plus'
    | 'gear'
    | 'link'
    | 'qr'
    | 'doc'
    | 'image'
    | 'video'
    | 'text'
    | 'chevron'
    | 'back'
    | 'close'
    | 'share'
    | 'trash'
    | 'up'
    | 'down'
    | 'bird'
    /** The bird's resting place while it flies. */
    | 'perch';
</script>

<script lang="ts">
  import Bird from './Bird.svelte';
  import { SILHOUETTE, VIEW_BOX } from './bird';

  const { name }: { name: IconName } = $props();

  // On a grid of 24. Circles and rects are elements below.
  const paths: Partial<Record<IconName, string>> = {
    computer: 'M8 20h8M12 16v4',
    laptop: 'M2.5 18.5h19',
    phone: 'M11 18.2h2',
    tablet: 'M11 18.4h2',
    person: 'M4 21c0-4 3.6-7 8-7s8 3 8 7',
    folder: 'M3 7.5a2 2 0 0 1 2-2h4l2 2.5h8a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z',
    check: 'M5 12.5l4.5 4.5L19 7.5',
    clock: 'M12 7v5l3.5 2',
    warning: 'M12 4.5l8.5 14.5h-17zM12 10v4M12 16.7v.1',
    plus: 'M12 5v14M5 12h14',
    gear: 'M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z',
    link: 'M10 14a4 4 0 0 0 5.7 0l3-3A4 4 0 0 0 13 5.3l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1',
    doc: 'M6.5 3h8l4 4v14h-12zM14 3.5V7.5h4M9.5 12.5h6M9.5 16h6',
    image: 'M21 15l-5-5-9 9',
    video: 'M10 9l5 3-5 3z',
    text: 'M5 7h14M5 12h14M5 17h9',
    qr: 'M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h2.5v2.5M20 14v6h-3M14 20v-.5',
    chevron: 'M9 6l6 6-6 6',
    back: 'M19 12H5M11 6l-6 6 6 6',
    close: 'M7 7l10 10M17 7L7 17',
    up: 'M12 19V5M6 11l6-6 6 6',
    down: 'M12 5v14M6 13l6 6 6-6',
    trash: 'M4 6.5h16M9.5 6.5v-2.5h5v2.5M6 6.5l1 14h10l1-14M10 10.5v6M14 10.5v6',
    share: 'M12 15V3M8 7l4-4 4 4M6 11H5v10h14V11h-1',
  };
</script>

{#if name === 'bird'}
  <svg class="icon bird" viewBox={VIEW_BOX} aria-hidden="true" focusable="false">
    <Bird />
  </svg>
{:else if name === 'perch'}
  <svg class="icon bird" viewBox={VIEW_BOX} aria-hidden="true" focusable="false">
    <!-- eslint-disable-next-line svelte/no-at-html-tags -->
    {@html SILHOUETTE}
  </svg>
{:else}
  <svg
    class="icon"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.75"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
    focusable="false"
  >
    {#if name === 'computer'}
      <rect x="3" y="4" width="18" height="12" rx="2" />
    {:else if name === 'laptop'}
      <rect x="5" y="5" width="14" height="10" rx="1.5" />
    {:else if name === 'phone'}
      <rect x="7" y="2.5" width="10" height="19" rx="2.5" />
    {:else if name === 'tablet'}
      <rect x="4.5" y="2.5" width="15" height="19" rx="2.5" />
    {:else if name === 'target'}
      <circle cx="12" cy="12" r="3.2" />
      <circle cx="12" cy="12" r="8.5" />
    {:else if name === 'person'}
      <circle cx="12" cy="8" r="4" />
    {:else if name === 'clock'}
      <circle cx="12" cy="12" r="9" />
    {:else if name === 'gear'}
      <circle cx="12" cy="12" r="3" />
    {:else if name === 'image'}
      <rect x="3" y="5" width="18" height="14" rx="2" />
      <circle cx="8.5" cy="10" r="1.5" />
    {:else if name === 'video'}
      <rect x="3" y="5" width="18" height="14" rx="2" />
    {/if}
    <path d={paths[name]} />
  </svg>
{/if}

<style>
  .icon {
    flex: none;
    inline-size: var(--hf-icon, 1.5rem);
    block-size: var(--hf-icon, 1.5rem);
  }

  /* As wide as the other glyphs of its size; its drawing is a little taller. */
  .bird {
    block-size: auto;
    aspect-ratio: 384 / 397;
  }
</style>
