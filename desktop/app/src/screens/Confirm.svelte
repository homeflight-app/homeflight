<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../lib/api';
  import type { AppEvent, PairFailure } from '../lib/api/types';
  import { t } from '../lib/i18n';
  import BigButton from '../lib/ui/BigButton.svelte';
  import Picture from '../lib/ui/Picture.svelte';
  import { find } from '../lib/ui/pictures';
  import { left } from './pair/doors';
  import Failed from './pair/Failed.svelte';
  import type { Asked } from './pair/flow';
  import Page from './pair/Page.svelte';

  interface Props extends Asked {
    failure?: PairFailure;
    ondone?: (name: string) => void;
    /** Back to where the person was. */
    onretry?: () => void;
    /** Out: after "No", or after "Yes" without waiting. */
    onclose?: () => void;
  }

  const {
    id,
    name,
    emojis,
    person,
    inviter,
    theyScanned,
    invited = false,
    failure,
    ondone,
    onretry,
    onclose,
  }: Props = $props();

  let failed = $state<PairFailure | null>(null);
  let answered = $state(false);

  const reason = $derived(failed ?? failure ?? null);
  const words = $derived.by(() => {
    const [a, b, c, d] = emojis.map((emoji) => {
      const picture = find(emoji);
      return picture ? t(`picture.${picture.index}`) : emoji;
    });
    return t('confirm.pictures', { a, b, c, d });
  });
  const title = $derived.by(() => {
    // Only a device of one's own says yes by reading the drawing: a person is asked too.
    if (answered)
      return t(theyScanned && !person ? 'confirm.finishing' : 'confirm.waiting', { name });
    return t(person && inviter ? 'confirm.ask_person' : 'confirm.ask', { name });
  });

  function handle(event: AppEvent): void {
    if (event.kind !== 'pairing' || event.id !== id) return;
    if (event.step.kind === 'paired') ondone?.(event.step.name);
    else if (event.step.kind === 'failed') failed = event.step.reason;
  }

  // The page changes at the tap, before the engine or the other side answers. "No" closes it.
  async function answer(accepted: boolean): Promise<void> {
    if (answered) return;
    answered = true;
    if (accepted) left.add(id);
    const told = api.pairConfirm(id, accepted);
    if (!accepted) onclose?.();
    try {
      await told;
    } catch {
      failed = 'other';
    }
  }

  onMount(() => api.onEvent(handle));
</script>

{#if reason}
  <Failed failure={reason} onretry={() => onretry?.()} onclose={() => onclose?.()} />
{:else}
  <Page sudden={answered ? 'close' : 'ask'}>
    <h1 aria-live="polite">{title}</h1>
    {#if !answered && (person || invited)}
      <!-- Invited, and this is a device of one's own: said before any yes. -->
      <p class="sub">{t(person ? 'confirm.person_text' : 'confirm.own_text')}</p>
    {/if}
    <div class="pictures" role="img" aria-label={words}>
      {#each emojis as emoji, i (i)}
        <Picture {emoji} />
      {/each}
    </div>
    {#snippet pin()}
      {#if answered}
        <!-- It cancels nothing: the pairing ends by itself. -->
        <BigButton variant="plain" onclick={() => onclose?.()}>{t('common.close')}</BigButton>
      {:else}
        <BigButton onclick={() => void answer(true)}>{t('confirm.yes')}</BigButton>
        <BigButton variant="plain" onclick={() => void answer(false)}>{t('confirm.no')}</BigButton>
      {/if}
    {/snippet}
  </Page>
{/if}

<style>
  /* Two by two in every window: the two screens are compared, so they look alike. */
  .pictures {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--hf-s2);
    margin: var(--hf-s3) var(--hf-s4) var(--hf-s4);
  }

  @media (max-width: 20rem) {
    .pictures {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
