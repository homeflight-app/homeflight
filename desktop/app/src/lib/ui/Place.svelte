<script lang="ts">
  import type { Destination } from '../api/types';
  import { t } from '../i18n';
  import Icon from './Icon.svelte';

  interface Props {
    destination: Destination | 'add';
    state?: 'rest' | 'drop' | 'choose';
    onclick: (event: MouseEvent) => void;
  }

  const { destination, state = 'rest', onclick }: Props = $props();

  const uid = $props.id();
  const to = $derived(destination === 'add' ? null : destination);
  const name = $derived(
    !to ? t('home.add') : to.kind === 'ownFolder' ? `${to.name}\n${to.folder ?? ''}` : to.name,
  );
  // Platforms 4 to 7 are phones and tablets: 5 an iPad and 7 an Android tablet.
  const glyph = $derived(
    !to
      ? 'plus'
      : to.kind === 'ownFolder' || to.platform < 4 || to.platform > 7
        ? 'computer'
        : to.platform === 5 || to.platform === 7
          ? 'tablet'
          : 'phone',
  );
</script>

<button
  class={['place', state, { add: !to }]}
  type="button"
  aria-label={to ? undefined : name}
  aria-labelledby={to ? `${uid}-verb ${uid}-name` : undefined}
  title={name}
  {onclick}
>
  {#if to}
    <!-- Read as "Send to Ana": two texts, so that none is cut into pieces. -->
    <span id="{uid}-verb" hidden>{t('home.send_to')}</span>
    <span id="{uid}-name" hidden>{name}</span>
  {/if}
  <span class={['circle', { person: to?.kind === 'person' }]}>
    {#if to?.kind === 'person'}
      <!-- Drawn by the style: as text it would be part of what the button shows but not of its name. -->
      <span class="initial" aria-hidden="true" data-letter={[...to.name][0]?.toLocaleUpperCase()}
      ></span>
    {:else}
      <Icon name={glyph} />
    {/if}
  </span>
  <span class={['name', { folder: to?.kind === 'ownFolder' }]}>
    {state === 'drop' ? t('home.drop') : name}
  </span>
</button>

<style>
  .place {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 0.375rem;
    /* The name may be wider than the circle. */
    width: 5.25rem;
    height: 100%;
    padding: var(--hf-s1) 0;
    font-size: 0.875rem;
    line-height: 1.0625rem;
    color: var(--hf-ink);
    text-align: center;
    background: none;
    border: 0;
    border-radius: 0.75rem;
    cursor: pointer;
  }

  .place:hover {
    background: var(--hf-ground);
  }

  .circle {
    display: grid;
    flex: none;
    place-items: center;
    width: 3.375rem;
    height: 3.375rem;
    color: var(--hf-sky);
    background: var(--hf-sky-tint);
    border-radius: 50%;
    transition: box-shadow var(--hf-quick) ease;
  }

  .person {
    font-size: 1.3125rem;
    font-weight: 600;
    color: var(--hf-land);
    background: var(--hf-land-tint);
  }

  .initial::before {
    content: attr(data-letter);
  }

  .add .circle {
    color: var(--hf-ink2);
    background: none;
    border: 1.5px solid var(--hf-edge);
  }

  /* A folder is a second line under its computer's name. */
  .name {
    display: -webkit-box;
    max-width: 100%;
    overflow: hidden;
    /* Lines break at spaces and hyphens; a word that fits in none ends with "…". */
    overflow-wrap: normal;
    text-overflow: ellipsis;
    white-space: pre-line;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
  }

  .name.folder {
    -webkit-line-clamp: 3;
    line-clamp: 3;
  }

  .choose .circle {
    box-shadow: inset 0 0 0 2px var(--hf-sky);
  }

  .drop .circle {
    box-shadow:
      0 0 0 3px var(--hf-paper),
      0 0 0 6px var(--hf-sky);
  }

  .choose,
  .drop {
    font-weight: 600;
    color: var(--hf-sky);
  }

  @media (forced-colors: active) {
    .circle {
      border: 1px solid ButtonText;
    }

    .drop .circle,
    .choose .circle {
      border: 3px solid Highlight;
    }
  }

  /* Large text: a list, the name beside its circle. */
  @media (max-width: 20rem) {
    .place {
      flex-direction: row;
      width: 100%;
      text-align: start;
    }

    .name,
    .name.folder {
      display: block;
      overflow: visible;
      overflow-wrap: anywhere;
      -webkit-line-clamp: none;
      line-clamp: none;
    }
  }
</style>
