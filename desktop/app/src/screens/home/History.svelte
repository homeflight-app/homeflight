<script lang="ts">
  import { onDestroy } from 'svelte';
  import { api } from '../../lib/api';
  import type { Transfer } from '../../lib/api/types';
  import { t } from '../../lib/i18n';
  import { time } from '../../lib/i18n/format';
  import { askAgain, firstSends, waits } from '../../lib/firstSend.svelte';
  import { cancel, noRoom, say, sending } from '../../lib/sending.svelte';
  import { retry as resend } from '../../lib/stores.svelte';
  import Item from '../../lib/ui/Item.svelte';
  import ItemSheet from '../../lib/ui/ItemSheet.svelte';
  import Clear from './Clear.svelte';
  import { days, ended, glyph, goesOn, nothingCame, pictures, sub, title, word } from './rows';
  import { sheet } from './sheet';

  interface Props {
    transfers: Transfer[];
    now: number;
    keepHistory: boolean;
  }

  const { transfers, now, keepHistory }: Props = $props();

  /** The row whose sheet is up; `gone` when what it names is no longer there. */
  let shown = $state<{ id: string; gone: boolean } | null>(null);

  const groups = $derived.by(() => {
    const all = days(
      transfers.filter((x) => !nothingCame(x)),
      now,
    );
    return keepHistory ? all : all.filter((day) => day.label === t('home.today'));
  });

  const picked = $derived.by(() => {
    for (const day of groups) {
      const x = day.items.find((item) => item.id === shown?.id);
      if (x) return { x, ...sheet(x, day.label, shown!.gone) };
    }
    return null;
  });

  function show(x: Transfer, gone = false): void {
    notCopied = false;
    shown = { id: x.id, gone };
  }
  const openLink = (x: Transfer) => void api.openLink(x.id).catch(() => show(x));
  const COPIED_MS = 2000;
  /** Whether the last copy from the sheet failed. */
  let notCopied = $state(false);
  let copiedTimer: ReturnType<typeof setTimeout> | undefined;

  async function copy(x: Transfer): Promise<void> {
    clearTimeout(copiedTimer);
    sending.copied = null;
    notCopied = false;
    try {
      await api.copyText(x.id);
    } catch {
      // Home's sentence is out of reach under a sheet.
      if (shown) notCopied = true;
      else say(t('first.failed'));
      return;
    }
    sending.copied = x.id;
    copiedTimer = setTimeout(() => (sending.copied = null), COPIED_MS);
  }
  onDestroy(() => {
    clearTimeout(copiedTimer);
    sending.copied = null;
  });
  const copyLabel = (x: Transfer) =>
    t(sending.copied === x.id ? 'received.copied' : 'received.copy');

  /** The text button of a received link or text, when the engine allows one or did it itself. */
  function action(x: Transfer): { label: string; onclick: () => void } | undefined {
    if (x.direction !== 'received' || !x.note) return undefined;
    if (!x.action || x.action.kind === 'show') return undefined;
    const { act } = x.action;
    if (act === 'openLink') return { label: t('received.open'), onclick: () => openLink(x) };
    if (act === 'copy' || act === 'copyCode') {
      return { label: copyLabel(x), onclick: () => void copy(x) };
    }
    return undefined;
  }

  /** A first send that was put off: a click on its row asks again. */
  const asks = (x: Transfer) => waits(x) && !firstSends.answered.includes(x.id);

  const ENDED_BADLY = ['failed', 'expired', 'declined', 'cancelled'];

  /** Whether a click on the row opens a folder, and not a sheet. */
  const opensFolder = (x: Transfer) =>
    !x.note &&
    !ENDED_BADLY.includes(x.state.kind) &&
    (x.direction === 'sent' || x.state.kind === 'delivered');

  function open(x: Transfer): void {
    if (asks(x)) return askAgain(x.id);
    if (x.direction === 'received' && x.note && x.note.text === null) return openLink(x);
    if (!opensFolder(x)) return void show(x);
    const opened = x.direction === 'sent' ? api.openSent(x.id) : api.openFolder(x.id);
    opened.catch(() => show(x, true));
  }

  function label(x: Transfer): string | undefined {
    if (asks(x)) return t('first.answer');
    if (x.direction === 'received' && x.note && x.note.text === null) return t('received.open');
    return opensFolder(x) ? t('received.open_folder') : undefined;
  }

  async function stop(id: string): Promise<void> {
    await cancel(id);
    shown = null;
  }

  async function retry(id: string): Promise<void> {
    try {
      await resend(id);
      shown = null;
    } catch (error) {
      if (noRoom(error)) {
        shown = null;
        say(t('send.no_space'));
        return;
      }
      // The files are not where they were.
      shown = { id, gone: true };
    }
  }
</script>

{#each groups as day (day.label)}
  <section aria-label={day.label}>
    <h2>{day.label}</h2>
    {#each day.items as x (x.id)}
      <Item
        glyph={glyph(x)}
        title={title(x)}
        way={x.direction}
        word={word(x)}
        sub={sub(x)}
        time={asks(x) || x.state.kind === 'declined' ? undefined : time(x.updated)}
        action={action(x)}
        onclick={() => open(x)}
        label={label(x)}
        pictures={pictures(x)}
      />
    {/each}
  </section>
{/each}

{#if groups.some((day) => day.items.some(ended))}
  <Clear />
{/if}

{#if picked}
  {#key picked.x.id}
    <ItemSheet
      glyph={glyph(picked.x)}
      picture={pictures(picked.x)[0]}
      title={title(picked.x)}
      way={picked.x.direction}
      word={word(picked.x)}
      when={picked.when}
      content={picked.content}
      note={notCopied ? t('first.failed') : picked.note}
      copied={sending.copied === picked.x.id}
      oncopy={picked.x.note && picked.x.note.text !== null ? () => void copy(picked.x) : undefined}
      onretry={picked.x.canRetry ? () => void retry(picked.x.id) : undefined}
      oncancel={goesOn(picked.x) ? () => void stop(picked.x.id) : undefined}
      onclose={() => (shown = null)}
    />
  {/key}
{/if}

<style>
  h2 {
    margin: var(--hf-s5) var(--home-margin, var(--hf-s4)) var(--hf-s1);
    font: var(--hf-note);
    font-weight: 600;
    color: var(--hf-ink2);
  }

  @media (min-width: 700px) {
    h2 {
      margin-top: 1.875rem;
    }
  }
</style>
