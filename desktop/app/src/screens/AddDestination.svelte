<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../lib/api';
  import { t } from '../lib/i18n';
  import { failed as relayFailed, relay, settled, trying } from '../lib/relay.svelte';
  import BigButton from '../lib/ui/BigButton.svelte';
  import Gear from '../lib/ui/Gear.svelte';
  import Icon from '../lib/ui/Icon.svelte';
  import FirewallAhead from './FirewallAhead.svelte';
  import InvitePerson from './InvitePerson.svelte';
  import Failed from './pair/Failed.svelte';
  import type { Asked, Failure, Page as Where, Start } from './pair/flow';
  import Join from './pair/Join.svelte';
  import Page from './pair/Page.svelte';
  import ShowCode from './pair/ShowCode.svelte';
  import Way from './pair/Way.svelte';

  interface Props {
    /** The first start: its own title, no arrow out of it. */
    first?: boolean;
    start?: Start;
    onasked?: (asked: Asked) => void;
    /** Out of the pages: Home, or the first page. */
    onclose?: () => void;
    /** Of the first start: Settings, before anything is joined. */
    onsettings?: () => void;
  }

  const { first = false, start = { page: 'what' }, onasked, onclose, onsettings }: Props = $props();

  /** An engine holds at most this many invitations nobody has opened. */
  const MAX_OPEN = 8;

  // svelte-ignore state_referenced_locally
  let page = $state<Where>(start.page);
  // svelte-ignore state_referenced_locally
  let name = $state(start.name ?? '');
  // svelte-ignore state_referenced_locally
  let link = $state(start.link);
  let failed = $state<{ why: Failure; link: boolean } | null>(null);

  const who = $derived(name.trim());
  // The engine names a device in at most 64 bytes.
  const valid = $derived(who !== '' && new TextEncoder().encode(who).length <= 64);

  function go(next: Where): void {
    link = undefined;
    failed = null;
    page = next;
  }

  /** Back to the three doors, or out. */
  function close(): void {
    onclose?.();
    go('what');
  }

  function fail(why: Failure, wasLink = false): void {
    failed = { why, link: wasLink };
  }

  function answer(asked: Asked): void {
    onasked?.({ ...asked, from: { page, name: who } });
  }

  // Said at the first tap, before a name is asked for.
  async function invite(): Promise<void> {
    if ((await api.invitations()).length >= MAX_OPEN) fail('tooMany');
    else go('name');
  }

  let wanted = 0;
  /** A door of the first page. No invitation goes out before it is known, and said, by which relay. */
  async function door(enter: () => unknown): Promise<void> {
    const mine = ++wanted;
    if (!first || ((await settled()) && mine === wanted)) await enter();
  }

  function settings(): void {
    wanted += 1;
    onsettings?.();
  }

  function submit(event: Event): void {
    event.preventDefault();
    if (valid) go('way');
  }

  const focus = (node: HTMLElement) => node.focus();

  // "Invite again" comes straight to the ways: the limit is said here too.
  onMount(async () => {
    if (start.page === 'way' && (await api.invitations()).length >= MAX_OPEN) fail('tooMany');
  });
</script>

{#if failed}
  <Failed
    failure={failed.why}
    link={failed.link}
    onretry={() => go(page)}
    onclose={close}
    onback={failed.why === 'tooMany' ? () => go('what') : undefined}
  />
{:else if page === 'what'}
  <Page onback={first ? undefined : onclose}>
    {#if first}
      <header><Icon name="bird" /><Gear onclick={settings} /></header>
      <h1 class="welcome">{t('welcome.send_to')}</h1>
      <p class="sub">{t('add.whose')}</p>
      <!-- There before what it says, or a screen reader may not say it. -->
      <p class={['relay', { failed: relayFailed() }]} aria-live="polite">
        {trying() || relayFailed() ? t(relay.said) : ''}
      </p>
    {:else}
      <h1>{t('add.whose')}</h1>
    {/if}
    <Way
      icon="phone"
      title={t('add.whose_mine')}
      detail={t('add.mine_sub')}
      onclick={() => void door(() => go(first ? 'show' : 'which'))}
    />
    <Way
      icon="person"
      title={t('add.whose_other')}
      detail={t('add.person_sub')}
      person
      onclick={() => void door(invite)}
    />
    <Way icon="link" title={t('invite.them')} person onclick={() => void door(() => go('paste'))} />
    {#if first}<FirewallAhead />{/if}
  </Page>
{:else if page === 'which'}
  <Page onback={() => go('what')}>
    <h1>{t('add.which_title')}</h1>
    <!-- A new computer shows, a new phone reads. -->
    <Way icon="computer" title={t('add.computer')} onclick={() => go('nums')} />
    <Way icon="phone" title={t('add.phone')} onclick={() => go('show')} />
  </Page>
{:else if page === 'show'}
  <ShowCode
    onasked={answer}
    onfail={fail}
    onback={() => go(first ? 'what' : 'which')}
    ontype={() => go('nums')}
  />
{:else if page === 'nums'}
  <Join
    onasked={answer}
    onfail={fail}
    onback={() => go(first ? 'what' : 'which')}
    onclose={close}
    onshow={() => go('show')}
  />
{:else if page === 'paste'}
  <Join invited onasked={answer} onfail={fail} onback={() => go('what')} onclose={close} />
{:else if page === 'name'}
  <Page onback={() => go('what')}>
    <h1>{t('invite.name_title')}</h1>
    <form id="invite-name" onsubmit={submit}>
      <label>
        {t('invite.name_label')}
        <input
          type="text"
          autocomplete="off"
          placeholder={t('invite.name_example')}
          bind:value={name}
          {@attach focus}
        />
      </label>
    </form>
    {#snippet pin()}
      <BigButton type="submit" form="invite-name" disabled={!valid}>
        {t('common.continue')}
      </BigButton>
    {/snippet}
  </Page>
{:else if page === 'way'}
  <Page onback={() => go('name')}>
    <h1>{t('invite.way_title')}</h1>
    <Way
      icon="link"
      title={t('invite.send')}
      detail={t('invite.send_sub_pc')}
      person
      onclick={() => go('copy')}
    />
    <Way
      icon="qr"
      title={t('invite.here')}
      detail={t('invite.here_sub')}
      person
      onclick={() => go('here')}
    />
  </Page>
{:else if page === 'copy'}
  <InvitePerson
    name={who}
    {link}
    onfail={(why) => fail(why, true)}
    onback={() => (link ? close() : go('way'))}
    ondone={close}
  />
{:else}
  <ShowCode person={who} onasked={answer} onfail={fail} onback={() => go('way')} />
{/if}

<style>
  /* As Home's. */
  header {
    --hf-icon: 1.875rem;
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin: -1.8125rem var(--hf-s4) 0.875rem;
    color: var(--hf-sky);
  }

  h1.welcome {
    font: var(--hf-say);
    letter-spacing: -0.02em;
  }

  .relay {
    margin: 0 var(--hf-s4);
    font: var(--hf-note);
    color: var(--hf-ink2);
  }

  .relay:not(:empty) {
    padding: var(--hf-s1) 0 var(--hf-s2);
  }

  .relay.failed {
    color: var(--hf-fail);
  }

  label {
    display: block;
    margin: 0.875rem var(--hf-s4) 0.75rem;
    font-size: 0.9375rem;
    font-weight: 600;
    color: var(--hf-ink2);
  }

  input {
    display: block;
    width: 100%;
    min-height: 3.375rem;
    margin-top: 0.375rem;
    padding: var(--hf-s2) 0.875rem;
    font: 400 1.25rem/1.5rem var(--font);
    color: var(--hf-ink);
    background: var(--hf-paper);
    border: 1px solid var(--hf-edge);
    border-radius: var(--hf-radius-s);
  }
</style>
