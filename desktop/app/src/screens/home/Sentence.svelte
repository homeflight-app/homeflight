<script lang="ts">
  import { api } from '../../lib/api';
  import type { Destination } from '../../lib/api/types';
  import { t } from '../../lib/i18n';
  import {
    cancel,
    forget,
    say,
    sending,
    undoHold,
    unsent,
    type Payload,
  } from '../../lib/sending.svelte';
  import { loadInvitations, stores, retry as resend } from '../../lib/stores.svelte';
  import BigButton from '../../lib/ui/BigButton.svelte';
  import Flight from '../../lib/ui/Flight.svelte';
  import Say from '../../lib/ui/Say.svelte';
  import { forgetExpired } from './expired.svelte';
  import type { Headline } from './headline';
  import type { Pending } from './pending';
  import { counted, goesOn, peerOf, said } from './rows';
  import { deviceOff, failTitle, goingTitle, waitLine, waitTitle } from './words';

  interface Props {
    head: Headline;
    /** The title of the pending things, when they are rows under this. */
    group?: string;
    /** The one pending thing, when there is only one. */
    only?: Pending;
    onagain?: (id: string) => void;
    oninvite?: (name: string) => void;
    dragging: boolean;
    paired: { name: string; first: boolean } | null;
    ondismiss: (id: string) => void;
    /** A page lies over Home. */
    covered?: boolean;
    /** Nothing is joined yet. */
    first?: boolean;
    /** Home's notice, said here too: one region speaks. */
    notice?: string;
  }

  const props: Props = $props();
  const { head, group = '', only, dragging, paired, ondismiss, notice, covered } = $derived(props);

  const DONE_MS = 4000;

  // The send whose bird was last seen on its way: it lands before the line goes.
  let flying = $state<string | null>(null);
  let freshPair = $state(false);

  const invitation = $derived(only?.kind === 'invitation' ? only.invitation : undefined);
  const old = $derived(only?.kind === 'expired' ? only.invitation : undefined);
  const holding = $derived(sending.held);
  const transfer = $derived(head.transfer);
  const landing = $derived(
    stores.transfers.find((x) => x.id === flying && x.state.kind === 'delivered'),
  );
  const flown = $derived(transfer ?? landing);
  $effect(() => {
    if (head.kind === 'going') flying = head.transfer!.id;
  });

  $effect(() => {
    if (!paired || paired.first) return;
    freshPair = true;
    const timer = setTimeout(() => (freshPair = false), DONE_MS);
    return () => clearTimeout(timer);
  });

  const places = $derived(stores.destinations.filter((d) => !d.ended));
  const where = $derived(places.length ? 'home.paste_where' : 'home.first_files');

  const sentence = $derived.by(() => {
    if (holding) return t('phone.sending_to', { name: holding.to.name });
    if (dragging) return t(places.length === 1 ? 'home.drop' : where);
    if (sending.choose) return t(where);
    if (sending.lost) return t('fail.other', { name: sending.lost });
    if (group) return group;
    if (old) return t('invite.expired', { name: old.nameHint });
    const x = transfer;
    switch (head.kind) {
      case 'failed':
        return failTitle(x!);
      case 'needsYou':
        return t('state.needs_you_desktop', { name: peerOf(x!) });
      case 'going':
        return goingTitle(x!);
      case 'offline':
        return t('home.offline');
      case 'waiting':
        return waitTitle(x!, true);
      case 'invitation':
        return t('invite.waiting', { name: invitation?.nameHint ?? '' });
      default:
        if (props.first) return t('home.first');
        // What Home says over this: not all is ready.
        return stores.refused ? '' : t('home.ready');
    }
  });

  const chip = $derived.by(() => {
    if (holding || dragging || sending.choose) return undefined;
    if (sending.lost) return 'failed';
    if (group || old) return undefined;
    if (head.kind === 'failed') return 'failed';
    if (head.kind === 'needsYou') return 'your_step';
    // Only a device that is off, or no network with something on its way.
    const waiting =
      (head.kind === 'offline' && transfer) || (head.kind === 'waiting' && deviceOff(transfer!));
    return waiting ? 'waiting' : undefined;
  });

  const plain = $derived(!group && !holding && !dragging && !sending.choose && !sending.lost);

  // Said aloud: the sentence when it changes, and the half-way mark.
  const half = $derived(
    plain && transfer?.state.kind === 'sending' && transfer.state.percent >= 50
      ? t('home.percent', { percent: 50 })
      : '',
  );

  // A question starts without the answers of before; one said during it is about what it got.
  const message = $derived(!dragging ? sending.message : null);

  function thing(payload: Payload): string {
    if ('note' in payload) {
      const { note } = payload;
      if (note.kind === 'text') return t('thing.text');
      return t('thing.link', { host: new URL(note.url).host });
    }
    const names = payload.files.map((path) => path.split(/[\\/]/).pop()!);
    return names.length === 1 ? names[0]! : counted('thing.', names);
  }

  /** What waits for the first device: more may come under the same sentence. */
  const kept = $derived(sending.choose && !places.length ? thing(sending.choose) : '');

  /** The button that stops a send: it takes it back while that is still on offer. */
  const takeBack = (id: string) => t(sending.undoable === id ? 'send.undo' : 'common.cancel');

  async function retry(id: string, to: Destination | string): Promise<void> {
    try {
      await resend(id);
    } catch (error) {
      say(unsent(error, typeof to === 'string' ? to : to.name));
    }
  }

  async function cancelInvitation(id: string): Promise<void> {
    await api.pairCancel(id);
    await loadInvitations();
  }

  const focus = (node: HTMLElement) => {
    node.querySelector('button')?.focus();
  };
</script>

<svelte:window
  onkeydown={(event) => {
    if (event.key === 'Escape' && !covered && sending.held) undoHold();
  }}
/>

<!-- The one live region. Each part is its own node, so that only what changes is read. -->
<p class="hidden" aria-live="polite">
  <span>{sentence}</span> <span>{kept}</span> <span>{half}</span> <span>{message}</span>
  <span>{notice}</span>
  <span>{sending.copied ? t('received.copied') : ''}</span>
</p>

{#if sentence}
  <Say text={sentence} {chip} />
{/if}

{#if holding}
  <Flight from={t('flight.this_computer')} to={holding.to.name} state={{ kind: 'preparing' }} />
  <p>{thing(holding.payload)}</p>
  <div class="actions" {@attach focus}>
    <BigButton variant="plain" onclick={undoHold}>{t('send.undo')}</BigButton>
  </div>
{:else if sending.choose}
  <p>{thing(sending.choose)}</p>
  <div class="actions">
    <BigButton variant="plain" onclick={() => (sending.choose = null)}>
      {t('common.cancel')}
    </BigButton>
  </div>
{:else if sending.lost}
  <div class="actions">
    <BigButton variant="plain" onclick={forget}>{t('fail.dismiss')}</BigButton>
  </div>
{:else if !dragging && !group}
  {#if flown}
    {#key flown.id}
      <Flight
        from={t('flight.this_computer')}
        to={peerOf(flown)}
        state={flown.state}
        offline={head.kind === 'offline'}
        onleft={() => (flying = null)}
      />
    {/key}
  {/if}
  {#if old}
    <div class="actions">
      <BigButton onclick={() => (forgetExpired(old.id), props.oninvite?.(old.nameHint))}>
        {t('invite.again')}
      </BigButton>
      <BigButton variant="plain" onclick={() => forgetExpired(old.id)}>
        {t('fail.dismiss')}
      </BigButton>
    </div>
  {:else if head.kind === 'going' && transfer}
    <!-- The bird's line is the progress: nothing is written under it, so nothing moves. -->
    {#if !['preparing', 'sending'].includes(transfer.state.kind)}
      <p>{said(transfer)}</p>
    {/if}
    <div class="actions">
      <BigButton variant="plain" onclick={() => void cancel(transfer.id)}>
        {takeBack(transfer.id)}
      </BigButton>
    </div>
  {:else if head.kind === 'failed' && transfer}
    {#if goesOn(transfer)}
      <p>{said(transfer)}.</p>
    {/if}
    <div class="actions">
      {#if transfer.state.kind !== 'declined'}
        <BigButton onclick={() => void retry(transfer.id, peerOf(transfer))}>
          {t('fail.retry')}
        </BigButton>
      {/if}
      {#if goesOn(transfer)}
        <BigButton variant="plain" onclick={() => void cancel(transfer.id)}>
          {t('common.cancel')}
        </BigButton>
      {/if}
      <BigButton variant="plain" onclick={() => ondismiss(transfer.id)}>
        {t('fail.dismiss')}
      </BigButton>
    </div>
  {:else if transfer}
    <!-- With a step of the user's, "nothing to do" would not be true. -->
    {#if head.kind !== 'needsYou'}
      <p>{waitLine(transfer, head.kind !== 'offline')}</p>
    {/if}
    <div class="actions">
      <BigButton variant="plain" onclick={() => void cancel(transfer.id)}>
        {takeBack(transfer.id)}
      </BigButton>
    </div>
  {:else if head.kind === 'invitation' && invitation}
    <div class="actions">
      <BigButton variant="plain" onclick={() => props.onagain?.(invitation.id)}>
        {t('fail.retry')}
      </BigButton>
      <BigButton variant="plain" onclick={() => void cancelInvitation(invitation.id)}>
        {t('pending.cancel_invitation')}
      </BigButton>
    </div>
  {:else if props.first}
    <p>{t('home.first_pc')}</p>
  {:else if head.kind === 'ready' && !stores.refused}
    <p>{t(paired?.first ? 'done.pc' : 'home.ready_hint_pc')}</p>
  {/if}
{/if}

{#if message}
  <p class="message">{message}</p>
{/if}
{#if paired?.first && head.kind !== 'ready'}
  <p class="message">{t('done.pc')}</p>
{:else if paired && !paired.first && freshPair}
  <p class="message">{t('confirm.done', { name: paired.name })}</p>
{/if}

<style>
  p {
    margin: 0 var(--home-margin, var(--hf-s4)) 0.375rem;
    color: var(--hf-ink2);
  }

  .message {
    margin-top: var(--hf-s3);
    color: var(--hf-ink);
  }

  .hidden {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: 0;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  /* Filled, then quiet, one under the other, from the leading margin. */
  .actions {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--hf-s1);
    margin: 0 var(--home-margin, var(--hf-s4));
  }

  .actions > :global(.primary) {
    width: min(22.5rem, 100%);
    margin-top: 0.625rem;
  }

  /* A quiet button's text starts where the sentence does. */
  .actions > :global(.plain) {
    --hf-quiet-pad: var(--home-quiet-pad);
    margin-inline-start: calc(-1 * var(--hf-quiet-pad));
  }
</style>
