<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../lib/api';
  import type { AppEvent } from '../lib/api/types';
  import { t } from '../lib/i18n';
  import { loadInvitations } from '../lib/stores.svelte';
  import BigButton from '../lib/ui/BigButton.svelte';
  import { unstarted } from './pair/flow';
  import Icon from '../lib/ui/Icon.svelte';
  import type { Failure } from './pair/flow';
  import Page from './pair/Page.svelte';

  interface Props {
    name: string;
    /** An invitation already made, sent once more. */
    link?: string;
    onfail: (failure: Failure) => void;
    onback: () => void;
    /** The link is out: Home says it is waiting. */
    ondone: () => void;
  }

  const { name, link: given, onfail, onback, ondone }: Props = $props();

  // svelte-ignore state_referenced_locally
  let link = $state<string | null>(given ?? null);
  let copied = $state(false);
  let box = $state<HTMLElement>();
  let id: string | null = null;
  let gone = false;
  /** Selected to be copied by hand: it may be out already. */
  let selected = false;
  const early: AppEvent[] = [];

  const message = $derived(link ? t('invite.message', { link }) : '');

  function hear(event: AppEvent): void {
    if (event.kind !== 'pairing' || given) return;
    if (id === null) return void early.push(event);
    if (event.id !== id) return;
    if (event.step.kind === 'showLink') link = event.step.link;
    else if (event.step.kind === 'failed') {
      onfail(navigator.onLine ? event.step.reason : 'offline');
    }
  }

  async function create(): Promise<void> {
    if (!navigator.onLine) return onfail('offline');
    let got: string;
    try {
      got = await api.pairStart({
        kind: 'invitePerson',
        by: 'link',
        folder: null,
        nameHint: name,
      });
    } catch (error) {
      return onfail(unstarted(error));
    }
    if (gone) return void api.pairCancel(got);
    id = got;
    for (const event of early) hear(event);
    await loadInvitations();
  }

  async function copy(): Promise<void> {
    try {
      await navigator.clipboard.writeText(message);
      copied = true;
    } catch {
      // No clipboard: the text is selected, for Ctrl+C.
      if (!box) return;
      getSelection()?.selectAllChildren(box);
      selected = true;
    }
  }

  /**
   * Copied by hand, whole or only its link, or with all the page. Written here: the focus goes to "Done"
   * at once, and WebKit then copies what is selected there, which is nothing.
   */
  function byHand(event: ClipboardEvent): void {
    const text = getSelection()?.toString() ?? '';
    if (!link || !text.includes(link) || !event.clipboardData) return;
    event.clipboardData.setData('text/plain', text.includes(message) ? message : text.trim());
    event.preventDefault();
    copied = true;
  }

  // Left before anything was copied, by Back or for another page: nothing is out, so nothing stays open.
  function leave(): void {
    if (given || copied || selected) return;
    gone = true;
    if (id) void api.pairCancel(id).then(loadInvitations);
  }

  function back(): void {
    // One that is out is not made again: the way back is Home, which says it waits.
    if (!given && (copied || selected)) ondone();
    else onback();
  }

  const focus = (node: HTMLElement) => node.querySelector('button')?.focus();

  onMount(() => {
    const stop = api.onEvent(hear);
    if (!given) void create();
    return () => {
      stop();
      leave();
    };
  });
</script>

<svelte:document oncopy={byHand} />

<Page onback={back}>
  <h1>{t('invite.copy_title', { name })}</h1>
  <p class="message" bind:this={box}>{message}</p>
  {#if copied}
    <p class="banner ok"><Icon name="check" />{t('invite.copied')}</p>
  {:else if !given}
    <p class="sub">{t('invite.valid')}</p>
  {/if}
  <p class="hidden" aria-live="polite">{copied ? t('invite.copied') : ''}</p>
  {#snippet pin()}
    {#if copied}
      <div class="one" {@attach focus}>
        <BigButton onclick={ondone}>{t('common.done')}</BigButton>
      </div>
      <BigButton variant="plain" onclick={() => void copy()}>{t('invite.copy_again')}</BigButton>
    {:else if link}
      <div class="one" {@attach focus}>
        <BigButton onclick={() => void copy()}>{t('invite.copy')}</BigButton>
      </div>
    {:else}
      <BigButton disabled>{t('invite.copy')}</BigButton>
    {/if}
  {/snippet}
</Page>

<style>
  .message {
    margin: 0.625rem var(--hf-s4) 0.875rem;
    padding: 0.875rem 1rem;
    font-size: 1.0625rem;
    line-height: 1.5rem;
    user-select: text;
    background: var(--hf-ground);
    border-radius: 0.875rem;
  }

  .one {
    display: grid;
  }

  .hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
</style>
