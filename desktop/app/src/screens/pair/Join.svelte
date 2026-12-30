<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import type { AppEvent, PairStart } from '../../lib/api/types';
  import { t } from '../../lib/i18n';
  import BigButton from '../../lib/ui/BigButton.svelte';
  import Icon from '../../lib/ui/Icon.svelte';
  import FirewallAhead from '../FirewallAhead.svelte';
  import { giveUp, held } from './doors';
  import { asked, type Asked, type Failure, unstarted } from './flow';
  import Page from './Page.svelte';

  interface Props {
    /** "I have been invited": a link or another person's numbers. */
    invited?: boolean;
    /** Nothing is joined yet: the engine begins to listen with this. */
    first?: boolean;
    onasked: (asked: Asked) => void;
    onfail: (failure: Failure, link: boolean) => void;
    onback: () => void;
    /** "Cancel" while joining. */
    onclose: () => void;
    /** To show a code here instead. */
    onshow?: () => void;
  }

  const {
    invited = false,
    first: alone = false,
    onasked,
    onfail,
    onback,
    onclose,
    onshow,
  }: Props = $props();

  const LINK = /https:\/\/homeflight\.app\/i#[\w-]+/;

  let value = $state('');
  let joining = $state<'code' | 'link' | null>(null);
  /** The numbers typed did not work. */
  let wrong = $state(false);
  /** What was pasted is not ours. */
  let foreign = $state(false);
  let id: string | null = null;
  let done = false;
  let early: AppEvent[] = [];
  let starts = 0;

  /** A link that fails within this time, with no pictures yet, is tried again by itself, once. */
  const EARLY_MS = 10_000;
  const AGAIN_MS = 2000;
  let link = '';
  let began = 0;
  let first: Failure | null = null;
  let again: ReturnType<typeof setTimeout> | undefined;

  function joinLink(): void {
    void join({ kind: 'joinLink', link, scanned: false });
  }

  /** The invitation is not spent by what the network or a busy file cut short; numbers may be. */
  function retries(failure: Failure): boolean {
    if (joining !== 'link' || first || !navigator.onLine) return false;
    if (!['other', 'timeout'].includes(failure) || Date.now() - began >= EARLY_MS) return false;
    first = failure;
    again = setTimeout(joinLink, AGAIN_MS);
    return true;
  }

  const grouped = (digits: string) => digits.replace(/(\d{3})(?=\d)/g, '$1 ');

  function fail(why: Failure): void {
    if (retries(why)) return;
    // The first try may have spent it: what went wrong then is what is said.
    const failure = why === 'used' && first ? first : why;
    const link = joining === 'link';
    joining = null;
    value = '';
    if (!navigator.onLine) onfail('offline', link);
    // Wrong numbers look like no answer: they are asked for again, on the same page.
    else if (!link && (failure === 'timeout' || failure === 'other')) wrong = true;
    else onfail(link && failure === 'other' ? 'timeout' : failure, link);
  }

  function hear(event: AppEvent): void {
    if (event.kind !== 'pairing' || done) return;
    if (event.id !== id) {
      if (joining && id === null) early.push(event);
      return;
    }
    const step = event.step;
    if (step.kind === 'emojis') {
      done = true;
      onasked({ ...asked(id, step, false), invited });
    } else if (step.kind === 'failed') {
      held.delete(id);
      id = null;
      fail(step.reason);
    }
  }

  async function join(start: PairStart): Promise<void> {
    if (!navigator.onLine) return onfail('offline', start.kind === 'joinLink');
    joining = start.kind === 'joinLink' ? 'link' : 'code';
    wrong = foreign = false;
    id = null;
    early = [];
    const mine = ++starts;
    let got: string;
    try {
      got = await api.pairStart(start);
    } catch (error) {
      if (mine === starts && !done) fail(unstarted(error));
      return;
    }
    if (mine !== starts || done) return giveUp(api.pairCancel, got);
    id = got;
    held.add(got);
    for (const event of early.filter((e) => e.kind === 'pairing' && e.id === got)) hear(event);
  }

  function input(event: Event): void {
    const field = event.currentTarget as HTMLInputElement;
    const found = invited ? LINK.exec(field.value)?.[0] : undefined;
    if (found) {
      value = link = found;
      began = Date.now();
      first = null;
      joinLink();
      return;
    }
    // A link typed by hand is left alone until it is one.
    if (invited && /[^\d\s]/.test(field.value)) {
      // What was pasted and is not ours goes away, and it is said.
      foreign = (event as InputEvent).inputType === 'insertFromPaste';
      value = foreign ? '' : field.value;
      field.value = value;
      return;
    }
    foreign = false;
    const digits = field.value.replace(/\D/g, '').slice(0, 9);
    value = grouped(digits);
    field.value = value;
    if (digits.length === 9) {
      void join({ kind: invited ? 'joinPersonCode' : 'joinCode', code: digits });
    }
  }

  const focus = (node: HTMLInputElement) => node.focus();

  onMount(() => {
    const stop = api.onEvent(hear);
    return () => {
      stop();
      clearTimeout(again);
      starts += 1;
      if (id && !done) giveUp(api.pairCancel, id);
    };
  });

  const title = $derived(t(invited ? 'invite.paste_title' : 'phone.numbers_title'));
</script>

{#if joining}
  <Page>
    <div class="waiting">
      <Icon name={joining === 'link' ? 'clock' : 'bird'} />
      <h1>{t(joining === 'link' ? 'invite.wait_other' : 'phone.connecting')}</h1>
      {#if joining === 'link'}
        <p class="sub">{t('invite.wait_other_text')}</p>
      {/if}
    </div>
    {#snippet pin()}
      <BigButton variant="plain" onclick={onclose}>{t('common.cancel')}</BigButton>
    {/snippet}
  </Page>
{:else}
  <Page {onback}>
    <h1>{title}</h1>
    {#if !invited && !wrong}
      <p class="sub">{t('add.other_open')}</p>
    {/if}
    <input
      class="field"
      type="text"
      inputmode={invited ? undefined : 'numeric'}
      autocomplete="off"
      spellcheck="false"
      aria-label={title}
      placeholder={invited ? '' : '000 000 000'}
      {value}
      oninput={input}
      {@attach focus}
    />
    <div aria-hidden="true">
      {#if wrong}
        <p class="sub error">{t('pair.numbers_wrong')}</p>
      {:else if foreign}
        <p class="banner"><Icon name="warning" />{t('phone.not_a_code')}</p>
      {/if}
    </div>
    {#if alone}<FirewallAhead />{/if}
    {#snippet pin()}
      {#if onshow}
        <BigButton variant="plain" onclick={onshow}>{t('add.show_code')}</BigButton>
      {/if}
    {/snippet}
  </Page>
{/if}
<!-- There before what it says, or a screen reader may not say it. -->
<p class="hidden" aria-live="polite">
  {wrong ? t('pair.numbers_wrong') : foreign ? t('phone.not_a_code') : ''}
</p>

<style>
  .hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
</style>
