<script lang="ts">
  import { api } from '../../lib/api';
  import type { Transfer } from '../../lib/api/types';
  import { t, tn } from '../../lib/i18n';
  import { answer } from '../../lib/firstSend.svelte';
  import { cancel, say, unsent } from '../../lib/sending.svelte';
  import { loadInvitations, retry } from '../../lib/stores.svelte';
  import BigButton from '../../lib/ui/BigButton.svelte';
  import Dialog from '../../lib/ui/Dialog.svelte';
  import Flight from '../../lib/ui/Flight.svelte';
  import Icon from '../../lib/ui/Icon.svelte';
  import { forgetExpired } from './expired.svelte';
  import { shownRows, type Pending } from './pending';
  import { asks, counted, glyph, goesOn, kindOf, peerOf, said, title } from './rows';
  import { failTitle, goingTitle, waitLine, waitState, waitTitle } from './words';

  interface Props {
    list: Pending[];
    online: boolean;
    ondismiss: (id: string) => void;
    onagain: (id: string) => void;
    oninvite: (name: string) => void;
  }

  const { list, online, ondismiss, onagain, oninvite }: Props = $props();

  interface Action {
    label: string;
    run: () => void;
  }

  interface View {
    glyph: 'image' | 'video' | 'doc' | 'link' | 'text';
    title: string;
    state: string;
    tone?: 'me' | 'bad';
    percent?: number;
    /** The sheet. */
    say: string;
    line?: string;
    flight?: Transfer;
    actions: Action[];
  }

  let all = $state(false);
  let picked = $state<string | null>(null);

  function view(item: Pending): View {
    if (item.kind === 'invitation' || item.kind === 'expired') {
      const { id, nameHint: name } = item.invitation;
      const shared = { glyph: 'link' as const, title: t('pending.invitation', { name }) };
      if (item.kind === 'expired') {
        return {
          ...shared,
          state: t('pending.expired'),
          tone: 'bad',
          say: t('invite.expired', { name }),
          actions: [
            { label: t('invite.again'), run: () => (forgetExpired(id), oninvite(name)) },
            { label: t('fail.dismiss'), run: () => forgetExpired(id) },
          ],
        };
      }
      return {
        ...shared,
        state: t('pending.unopened'),
        say: t('invite.waiting', { name }),
        actions: [
          { label: t('fail.retry'), run: () => onagain(id) },
          {
            label: t('pending.cancel_invitation'),
            run: () => void api.pairCancel(id).then(loadInvitations),
          },
        ],
      };
    }
    const x = item.transfer;
    const name = peerOf(x);
    const icon = glyph(x);
    const stop = { label: t('pending.cancel_send'), run: () => void cancel(x.id) };
    if (item.kind === 'ask') {
      const kind = kindOf(x.names);
      const from = !x.names.length
        ? title(x)
        : kind === 'files'
          ? tn('received.title', x.names.length, { name })
          : counted('received.', x.names, { name });
      const reply = (accept: boolean) => () =>
        void answer(x, accept).catch(() => say(t('first.failed')));
      return {
        glyph: icon,
        title: from,
        state: t('first.waiting'),
        tone: 'me',
        say: asks(x, name),
        line: t('first.all_waiting'),
        actions: [
          { label: t('first.accept'), run: reply(true) },
          { label: t('first.decline'), run: reply(false) },
        ],
      };
    }
    const sent = { glyph: icon, title: title(x) };
    if (item.kind === 'failed') {
      const again = {
        label: t('fail.retry'),
        run: () => void retry(x.id).catch((error) => say(unsent(error, name))),
      };
      const hide = { label: t('fail.dismiss'), run: () => ondismiss(x.id) };
      return {
        ...sent,
        state: t('chip.failed'),
        tone: 'bad',
        say: failTitle(x),
        line: goesOn(x) ? `${said(x)}.` : undefined,
        actions:
          x.state.kind === 'declined' ? [hide] : goesOn(x) ? [again, stop, hide] : [again, hide],
      };
    }
    if (item.kind === 'need') {
      return {
        ...sent,
        state: t('pending.ready'),
        tone: 'me',
        say: t('state.needs_you_desktop', { name }),
        actions: [stop],
      };
    }
    const { kind } = x.state;
    if (kind === 'preparing' || kind === 'sending' || kind === 'retrying') {
      return {
        ...sent,
        state: t(kind === 'preparing' ? 'pending.preparing' : 'pending.sending'),
        // A sliver while there is nothing to measure.
        percent: x.state.kind === 'sending' ? x.state.percent : 3,
        say: goingTitle(x),
        flight: x,
        actions: [stop],
      };
    }
    return {
      ...sent,
      state: waitState(x, online),
      say: waitTitle(x, online),
      line: waitLine(x, online),
      actions: [stop],
    };
  }

  /** The percentage is not written: a reader hears it. */
  function named({ title, state, percent }: View): string {
    const heard = percent === undefined ? [] : [t('home.percent', { percent })];
    return [title, state, ...heard].join(', ');
  }

  const rows = $derived(shownRows(list, all).map((item) => ({ id: item.id, ...view(item) })));
  const found = $derived(list.find((item) => item.id === picked));
  const sheet = $derived(found && view(found));

  function act(action: Action): void {
    picked = null;
    action.run();
  }

  /** There is no button to close it: a click outside does, and Escape. */
  function outside(event: MouseEvent): void {
    if (!(event.target instanceof HTMLDialogElement)) return;
    const box = event.target.getBoundingClientRect();
    const { clientX: x, clientY: y } = event;
    if (x < box.left || x > box.right || y < box.top || y > box.bottom) picked = null;
  }
</script>

<div class="group">
  {#each rows as row (row.id)}
    <button class="row" type="button" aria-label={named(row)} onclick={() => (picked = row.id)}>
      <span class="square"><Icon name={row.glyph} /></span>
      <span class="text">
        <span class="title">{row.title}</span>
        <span class={['state', row.tone]}>
          {#if row.tone}<Icon name={row.tone === 'me' ? 'target' : 'warning'} />{/if}
          {row.state}
        </span>
        {#if row.percent !== undefined}
          <span class="line" aria-hidden="true"><i style:width="{row.percent}%"></i></span>
        {/if}
      </span>
      <span class="go"><Icon name="chevron" /></span>
    </button>
  {/each}
</div>
{#if rows.length < list.length}
  <div class="more">
    <BigButton variant="plain" onclick={() => (all = true)}>
      {t('home.pending_more', { count: list.length - rows.length })}
    </BigButton>
  </div>
{/if}

{#if sheet}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="pending-sheet" onclick={outside}>
    {#key picked}
      <Dialog title={sheet.say} focusSelf onclose={() => (picked = null)}>
        {#snippet buttons()}
          {#if sheet.flight}
            <Flight
              from={t('flight.this_computer')}
              to={peerOf(sheet.flight)}
              state={sheet.flight.state}
              offline={!online}
            />
          {/if}
          {#if sheet.line}
            <p>{sheet.line}</p>
          {/if}
          {#each sheet.actions as action, index (action.label)}
            <BigButton
              variant={index > 0 || sheet.actions.length === 1 ? 'plain' : undefined}
              onclick={() => act(action)}
            >
              {action.label}
            </BigButton>
          {/each}
        {/snippet}
      </Dialog>
    {/key}
  </div>
{/if}

<style>
  .group {
    margin: 0.375rem 0 0.25rem;
  }

  .row {
    position: relative;
    display: grid;
    grid-template-columns: 2.75rem minmax(0, 1fr) auto;
    gap: var(--hf-s3);
    align-items: center;
    width: 100%;
    min-height: 4.25rem;
    padding: var(--hf-s2) var(--home-margin, var(--hf-s4));
    font: var(--hf-body);
    color: var(--hf-ink);
    text-align: start;
    background: none;
    border: 0;
    cursor: pointer;
    transition: background-color var(--hf-quick) ease;
  }

  .row:hover {
    background: var(--hf-ground);
  }

  .row:focus-visible {
    outline-offset: -3px;
  }

  .square {
    display: grid;
    place-items: center;
    width: 2.75rem;
    height: 2.75rem;
    color: var(--hf-ink2);
    background: var(--hf-ground);
    border-radius: var(--hf-radius-s);
  }

  .row:hover .square {
    background: var(--hf-paper);
  }

  .text {
    display: flex;
    flex-direction: column;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .title {
    font: var(--hf-row-font);
  }

  .state {
    --hf-icon: 1.0625rem;
    display: flex;
    align-items: center;
    gap: 0.3125rem;
    font: 400 0.9375rem/1.1875rem var(--font);
    color: var(--hf-ink2);
  }

  .state.me {
    font-weight: 600;
    color: var(--hf-sky);
  }

  .state.bad {
    font-weight: 600;
    color: var(--hf-fail);
  }

  .go {
    --hf-icon: 1.125rem;
    display: flex;
    color: var(--hf-ink2);
  }

  .line {
    display: block;
    max-width: 26.25rem;
    height: 3px;
    margin-top: 0.4375rem;
    overflow: hidden;
    background: var(--hf-line);
    border-radius: 2px;
  }

  .line i {
    display: block;
    height: 100%;
    background: var(--hf-sky);
    border-radius: 2px;
  }

  .more {
    --hf-quiet-pad: var(--home-quiet-pad);
    margin: 0 calc(var(--home-margin, var(--hf-s4)) - var(--hf-quiet-pad));
  }

  /* A long row: the hairline of the day's list, and the progress on it. */
  @media (min-width: 700px) {
    .row::after {
      content: '';
      position: absolute;
      bottom: 0;
      inset-inline: calc(var(--home-margin) + 2.75rem + var(--hf-s3)) var(--home-margin);
      border-bottom: 1px solid var(--hf-line);
    }

    .line {
      position: absolute;
      z-index: 1;
      inset-inline: calc(var(--home-margin) + 2.75rem + var(--hf-s3)) var(--home-margin);
      bottom: -1px;
      max-width: none;
      margin: 0;
      background: none;
    }
  }

  /* The dialog's own parts, one under the other. */
  .pending-sheet :global(dialog[open]) {
    --home-margin: 0px;
    width: min(27.5rem, calc(100% - 2rem));
  }

  .pending-sheet :global(.buttons) {
    flex-direction: column;
    flex-wrap: nowrap;
    align-items: stretch;
    margin-top: var(--hf-s3);
  }

  p {
    margin: 0;
    color: var(--hf-ink2);
  }
</style>
