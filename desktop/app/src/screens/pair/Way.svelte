<script lang="ts">
  import Icon, { type IconName } from '../../lib/ui/Icon.svelte';

  interface Props {
    icon: IconName;
    title: string;
    detail?: string;
    /** Another person's: green, as everywhere else. */
    person?: boolean;
    onclick: () => void;
  }

  const { icon, title, detail, person = false, onclick }: Props = $props();
</script>

<button class="way" type="button" {onclick}>
  <span class={['circle', { person }]}><Icon name={icon} /></span>
  <span class="text">
    <span class="title">{title}</span>
    {#if detail}
      <span class="detail">{detail}</span>
    {/if}
  </span>
  <span class="arrow"><Icon name="chevron" /></span>
</button>

<style>
  .way {
    display: flex;
    flex: none;
    align-items: center;
    gap: 0.875rem;
    min-height: 5.5rem;
    margin: 0 var(--hf-s4) var(--hf-s3);
    padding: 0.875rem 0.875rem 0.875rem 1rem;
    color: var(--hf-ink);
    text-align: start;
    background: var(--hf-ground);
    border: 0;
    border-radius: 1.125rem;
    cursor: pointer;
  }

  .way:hover {
    background: var(--hf-sky-tint);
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
  }

  .way:hover .circle:not(.person) {
    background: var(--hf-paper);
  }

  .person {
    color: var(--hf-land);
    background: var(--hf-land-tint);
  }

  .text {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
  }

  .title {
    font: 600 1.125rem/1.4375rem var(--font);
  }

  .detail {
    margin-top: 0.125rem;
    font-size: 0.9375rem;
    line-height: 1.25rem;
    color: var(--hf-ink2);
  }

  .arrow {
    --hf-icon: 1.125rem;
    display: inline-flex;
    color: var(--hf-ink2);
  }

  /* Large text on a narrow window: the words alone, so that none is cut. */
  @media (max-width: 20rem) {
    .way {
      padding-inline: var(--hf-s2);
    }

    .circle,
    .arrow {
      display: none;
    }
  }
</style>
