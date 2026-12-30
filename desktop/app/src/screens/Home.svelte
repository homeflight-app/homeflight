<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../lib/api';
  import type { Destination, NoteInput } from '../lib/api/types';
  import { onDrop, type Drag } from '../lib/drop';
  import { firstSends } from '../lib/firstSend.svelte';
  import { t } from '../lib/i18n';
  import { picking } from '../lib/picking';
  import { files as readFiles, recover, say, send, sending } from '../lib/sending.svelte';
  import { load, loadInvitations, stores } from '../lib/stores.svelte';
  import Gear from '../lib/ui/Gear.svelte';
  import Icon from '../lib/ui/Icon.svelte';
  import Place from '../lib/ui/Place.svelte';
  import Again from './home/Again.svelte';
  import { network } from './home/online.svelte';
  import { dismissals } from './home/dismissed.svelte';
  import Ended from './home/Ended.svelte';
  import { expire, expired, nothingYet, watchExpired } from './home/expired.svelte';
  import { headline } from './home/headline';
  import History from './home/History.svelte';
  import { copied, held, note, written } from './home/paste';
  import { groupTitle, listed, pending } from './home/pending';
  import Invited from './home/Invited.svelte';
  import Pending from './home/Pending.svelte';
  import Refused from './home/Refused.svelte';
  import Sentence from './home/Sentence.svelte';
  import RelaySaid from './pair/RelaySaid.svelte';

  interface Props {
    onadd?: () => void;
    onsettings?: () => void;
    files?: string[][];
    /** Says that `files` are being read: they are not to be given again. */
    ontaken?: () => void;
    /** The device just paired, and whether it was this computer's first. */
    paired?: { name: string; first: boolean } | null;
    /** A page lies over Home: its keys are not for Home. */
    covered?: boolean;
    /** An invitation that ran out is made again, with the same name. */
    oninvite?: (name: string) => void;
    /** "I have been invited", while nothing is joined. */
    onjoin?: () => void;
  }

  const props: Props = $props();
  const {
    onadd,
    onsettings,
    files,
    ontaken,
    paired = null,
    oninvite,
    onjoin,
    covered = false,
  } = $derived(props);

  const net = network();
  const online = $derived(net.online);
  let now = $state(Math.floor(Date.now() / 1000));
  let keepHistory = $state(true);
  let dragging = $state(false);
  let over = $state<string | null>(null);
  const dismissed = dismissals();
  // One selection is read after the other: a later one is added to what waits.
  let reading = Promise.resolve();
  let main = $state<HTMLElement>();

  // Who ended the relation is never a target.
  const targets = $derived(stores.destinations.filter((d) => !d.ended));
  const ended = $derived(stores.destinations.filter((d) => d.ended));
  /** The one just paired may not be listed yet. */
  const first = $derived(nothingYet() && !paired);
  const list = $derived(
    pending({
      transfers: stores.transfers,
      invitations: stores.invitations,
      expired: expired.list,
      dismissed: dismissed.ids,
      answered: firstSends.answered,
    }),
  );
  /** From two on they are rows under a title that only counts. */
  const group = $derived(list.length > 1 ? groupTitle(list, online) : '');
  const only = $derived(list.length === 1 ? list[0] : undefined);
  const head = $derived(headline(stores.transfers, stores.invitations, dismissed.ids, online));
  // The invitation whose link is being copied again.
  let again = $state<string | null>(null);
  const invitation = $derived(stores.invitations.find((open) => open.id === again));
  const invite = (name: string) => (oninvite ? oninvite(name) : onadd?.());

  const aside = $derived(!!(sending.held || sending.choose || sending.lost));
  // While the title says what was just chosen, one thing alone has its row too: no dialog then.
  const rows = $derived(group || aside ? list : []);
  $effect(() => {
    firstSends.rows = rows.length > 0;
    return () => (firstSends.rows = false);
  });
  $effect(() => expire(stores.invitations, Math.max(now, Math.floor(Date.now() / 1000))));
  // Under a drawn flight, the bird's corner keeps its silhouette.
  const flying = $derived(
    !!sending.held || (!group && !!head.transfer && !dragging && !sending.choose && !sending.lost),
  );
  const hint = /Mac/i.test(navigator.platform) ? 'home.drop_hint_mac' : 'home.drop_hint';

  async function click(to: Destination, event: MouseEvent): Promise<void> {
    // The second click of a double one asks for nothing more.
    if (event.detail > 1) return;
    const chosen = sending.choose;
    if (chosen) return send(to, chosen);
    const payload = await readFiles(await picking(() => api.pickFiles(), []));
    if (payload) await send(to, payload);
  }

  async function dropFiles(to: Destination, paths: string[]): Promise<void> {
    const payload = await readFiles(paths);
    if (payload) await send(to, payload);
  }

  /** Files that come with no place named: with one destination they go there, else it is asked. */
  function put(paths: string[]): void {
    const only = targets.length === 1 && !sending.choose ? targets[0] : undefined;
    if (only) void dropFiles(only, paths);
    else queue(paths);
  }

  function queue(selection: string[]): void {
    const next = () => wait(selection);
    reading = reading.then(next, next);
  }

  function placeAt(x: number, y: number): Destination | undefined {
    const tile = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-place]');
    return targets.find((d) => d.id === tile?.dataset.place);
  }

  function drag(event: Drag): void {
    dragging = event.kind === 'over';
    over = event.kind === 'over' ? (placeAt(event.x, event.y)?.id ?? null) : null;
    if (event.kind !== 'drop') return;
    const to = placeAt(event.x, event.y);
    if (to) void dropFiles(to, event.paths);
    // Not what is dropped on a page or a sheet over Home.
    else if (main?.contains(document.elementFromPoint(event.x, event.y))) put(event.paths);
  }

  function sendNote(value: NoteInput, to?: Destination): void {
    const only = targets.length === 1 ? targets[0] : undefined;
    if (to ?? only) void send((to ?? only)!, { note: value });
    else {
      sending.message = null;
      sending.choose = { note: value };
    }
  }

  function paste(event: ClipboardEvent): void {
    // Not for Home under a page or a question, whatever has the focus: the button pressed there may be gone.
    if (covered || document.querySelector('dialog[open]')) return;
    const target = event.target;
    if (target instanceof Element && target.closest('input, textarea, dialog, [contenteditable]'))
      return;
    const data = event.clipboardData;
    if (!data || held()) return;
    const paths = copied(data);
    if (paths.length > 0) return put(paths);
    const value = note(written(data));
    if (value) return sendNote(value);
    // Files whose place the page is not told: the system tells it, else it says how to send them.
    const some = data.types?.includes('Files');
    const tell = (found: string[]) => (found.length > 0 ? put(found) : some && say(t(hint)));
    void api.copiedFiles().then(tell, () => tell([]));
  }

  // Text and addresses dragged in; files come through `onDrop`.
  function textOver(event: DragEvent): void {
    event.preventDefault();
    if (!event.dataTransfer?.types.includes('text/plain')) return;
    dragging = true;
    over = placeAt(event.clientX, event.clientY)?.id ?? null;
  }

  function textDrop(event: DragEvent): void {
    event.preventDefault();
    dragging = false;
    over = null;
    const value = note(event.dataTransfer?.getData('text/plain') ?? '');
    const to = placeAt(event.clientX, event.clientY);
    // With nobody yet it waits, wherever it falls.
    if (value && (to || (targets.length === 0 && !covered))) sendNote(value, to);
  }

  function key(event: KeyboardEvent): void {
    if (event.key === 'Escape' && !covered && sending.choose) sending.choose = null;
  }

  async function wait(selection: string[]): Promise<void> {
    // A refused selection leaves what was waiting as it is.
    const payload = await readFiles(selection);
    if (!payload) return;
    const before = sending.choose;
    if (!before || !('files' in before)) {
      sending.message = null;
      sending.choose = payload;
    } else sending.choose = await readFiles([...new Set([...before.files, ...selection])]);
  }

  $effect(() => {
    if (!files) return;
    for (const selection of files) queue(selection);
    ontaken?.();
  });

  onMount(() => {
    // App says a failure.
    void load().then(() => (recover(), dismissed.prune(stores.transfers)), Boolean);
    void loadInvitations();
    void api.settings().then((settings) => (keepHistory = settings.keepHistory));
    const stopDrop = onDrop(drag);
    const stopExpired = watchExpired();
    const timer = setInterval(() => (now = Math.floor(Date.now() / 1000)), 30000);
    return () => {
      stopDrop();
      stopExpired();
      clearInterval(timer);
    };
  });

  const sameDay = (a: number, b: number) =>
    new Date(a * 1000).toDateString() === new Date(b * 1000).toDateString();

  const notice = $derived(
    stores.newDevice && sameDay(stores.newDevice.at, now)
      ? `${t('notice.new_device', { name: stores.newDevice.name })}. ${t('notice.new_device_text')}`
      : undefined,
  );

  const rest = $derived(
    listed(stores.transfers, rows, head.kind === 'failed' ? undefined : head.transfer),
  );
</script>

<svelte:window
  onpaste={paste}
  onkeydown={key}
  ondragover={textOver}
  ondragleave={(event) => {
    if (!event.relatedTarget) dragging = false;
  }}
  ondrop={textDrop}
/>

<main bind:this={main}>
  <header>
    <span class={['bird', { flying }]} role="img" aria-label={t('app.name')}>
      <Icon name={flying ? 'perch' : 'bird'} />
    </span>
    <Gear onclick={onsettings} />
  </header>

  <Refused />
  <Sentence
    {head}
    {group}
    {only}
    {dragging}
    {paired}
    {notice}
    {covered}
    {first}
    ondismiss={dismissed.add}
    onagain={(id) => (again = id)}
    oninvite={invite}
  />
  {#if rows.length}
    <Pending
      list={rows}
      {online}
      ondismiss={dismissed.add}
      onagain={(id) => (again = id)}
      oninvite={invite}
    />
  {/if}

  {#if notice}
    <p class="notice">{notice}</p>
  {/if}

  {#if first}<RelaySaid />{/if}
  <h2>{t('home.send_to')}</h2>
  <div class="places">
    {#each targets as destination (destination.id)}
      <div data-place={destination.id}>
        <Place
          {destination}
          state={over === destination.id ? 'drop' : sending.choose ? 'choose' : 'rest'}
          onclick={(event) => void click(destination, event)}
        />
      </div>
    {/each}
    <Place destination="add" onclick={() => onadd?.()} />
  </div>
  {#each ended as destination (destination.id)}
    <div class="ended"><Ended {destination} /></div>
  {/each}

  {#if first}
    <Invited onclick={onjoin} />
  {:else}
    <History transfers={rest} {now} {keepHistory} />
  {/if}
</main>

{#if invitation}
  <Again {invitation} onclose={() => (again = null)} />
{/if}

<style>
  /* One composition from margin to margin. The parts under it, the list too, read the margin. */
  main {
    --home-margin: var(--hf-s4);
    --home-quiet-pad: min(0.625rem, var(--home-margin) - 6px); /* Leaves room for the ring. */
    container-type: inline-size;
    min-height: 100vh;
    padding-bottom: var(--hf-s5);
  }

  header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    min-height: 3.875rem;
    padding: var(--hf-s2) var(--home-margin) 0.875rem;
  }

  .bird {
    --hf-icon: 1.875rem;
    display: flex;
    color: var(--hf-sky);
  }

  .bird.flying {
    color: var(--hf-arc);
  }

  h2 {
    margin: var(--hf-s5) var(--home-margin) var(--hf-s2);
    font: var(--hf-note);
    font-weight: 600;
    color: var(--hf-ink2);
  }

  /* A place is 84 wide and its circle 54: the first circle starts at the margin. */
  .places {
    display: flex;
    flex-wrap: wrap;
    gap: var(--hf-s1);
    margin: 0 calc(var(--home-margin) - 0.9375rem);
  }

  .ended :global(.row) {
    padding-inline: 0;
    background: var(--hf-paper);
  }

  .ended {
    margin: var(--hf-s2) var(--home-margin) 0;
  }

  .notice {
    margin: var(--hf-s3) var(--home-margin) 0;
  }

  @media (min-width: 700px) {
    main {
      --home-margin: min(7.5rem, calc(6.25vw - 10px));
    }

    header {
      min-height: 4.75rem;
      padding-top: 1.125rem;
    }

    h2 {
      margin-top: 1.875rem;
    }

    .places {
      gap: var(--hf-s2) var(--hf-s2);
    }
  }

  @media (max-width: 20rem) {
    .places {
      flex-direction: column;
      margin: 0 var(--home-margin);
    }
  }
</style>
