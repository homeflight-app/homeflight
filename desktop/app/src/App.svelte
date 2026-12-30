<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api } from './lib/api';
  import { askAll } from './lib/firstSend.svelte';
  import { chosenLanguage, currentLocale, t } from './lib/i18n';
  import type { AppEvent, PairFailure } from './lib/api/types';
  import BigButton from './lib/ui/BigButton.svelte';
  import Screen from './lib/ui/Screen.svelte';
  import Quit from './lib/ui/Quit.svelte';
  import Sheet from './lib/ui/Sheet.svelte';
  import { quit, say } from './lib/sending.svelte';
  import { load, loadInvitations, stores } from './lib/stores.svelte';
  import { theme } from './lib/theme.svelte';
  import AddDestination from './screens/AddDestination.svelte';
  import Confirm from './screens/Confirm.svelte';
  import FirstSend from './screens/FirstSend.svelte';
  import Home from './screens/Home.svelte';
  import NoKeyring from './screens/NoKeyring.svelte';
  import Stuck from './screens/Stuck.svelte';
  import { expire, expired } from './screens/home/expired.svelte';
  import { held, left } from './screens/pair/doors';
  import { asked, type Asked, type Start } from './screens/pair/flow';
  import Settings from './screens/Settings.svelte';
  import Welcome from './screens/Welcome.svelte';

  type ScreenName = 'welcome' | 'home' | 'add' | 'settings' | 'nokeyring' | 'stuck' | 'failed';

  let screen = $state<ScreenName>('home');
  // The four pictures on screen, and what their pairing came to.
  let active = $state<(Asked & { failure?: PairFailure }) | null>(null);
  // Questions that came while another was on screen, in the order they came.
  let later: Asked[] = [];
  // Where the pages for adding start again after "Try again".
  let resume = $state<Start>();
  // The selections of `homeflight send` that Home has not taken yet.
  let files = $state<string[][]>();
  // The device just paired, for Home to say so.
  let paired = $state<{ name: string; first: boolean } | null>(null);

  // A question takes Settings' place too.
  const settings = $derived(screen === 'settings' && !active);
  const adding = $derived(!!active || screen === 'add');

  // Who was invited, by pairing: the one who joins says the name of their device.
  const invited: Record<string, string> = {};

  function ask(question: Asked): void {
    if (question.person && question.inviter) invited[question.id] = question.name;
    // Never one question in the place of another under the finger; one that failed asks nothing.
    if (!active || active.failure || active.id === question.id) active = question;
    else later = [...later.filter((other) => other.id !== question.id), question];
  }

  function askNext(): void {
    const next = later.shift();
    if (next) ask(next);
  }

  // The list of destinations may not have arrived yet: a pairing that ended well goes home.
  function goHome(name: string): void {
    paired = { name, first: screen === 'welcome' };
    active = null;
    resume = undefined;
    screen = 'home';
    askNext();
  }

  /** Out of the pages: Home, or the first page while nothing is joined nor invited. */
  async function leavePages(): Promise<void> {
    active = null;
    early = false;
    resume = undefined;
    await loadInvitations();
    screen = nothingYet() ? 'welcome' : 'home';
    askNext();
  }

  // An invitation out is already something for Home to say.
  const nothingYet = () =>
    stores.destinations.length + stores.invitations.length + expired.list.length === 0;

  // One put away on Home does not come back with the next window.
  let ran: string[] = [];
  $effect(() => {
    const now = expired.list.map((invitation) => invitation.id);
    for (const id of ran) if (!now.includes(id)) void api.pairCancel(id);
    ran = now;
  });

  const WHY: Partial<Record<PairFailure, string>> = {
    refused: 'pair.failed_refused_text',
    timeout: 'pair.failed_timeout',
    already: 'pair.failed_already',
  };
  /** One that failed after "Yes" with its page left: Home says it. */
  function sayFailed(reason: PairFailure): void {
    const why = WHY[reason];
    say(why ? `${t('pair.failed_refused')}. ${t(why)}` : t('pair.failed_refused'));
    if (screen === 'welcome') screen = 'home';
  }

  /** What happened while there was no window. */
  async function takeNews(): Promise<void> {
    const news = await api.pairNews?.();
    if (!news) return;
    for (const id of news.answered) left.add(id);
    expire([...news.expired, ...stores.invitations], Math.floor(Date.now() / 1000));
    if (screen === 'welcome' && !nothingYet()) screen = 'home';
    for (const { id, step, inviter } of news.steps) {
      if (step.kind !== 'emojis') hearPairing({ kind: 'pairing', id, step });
      // The page that held it went with its window: any question is asked here.
      else if (!held.has(id) && !left.has(id))
        ask({ ...asked(id, step, inviter), invited: !inviter });
    }
  }

  function retry(): void {
    const from = active?.from;
    if (!from) return void leavePages();
    resume = from;
    active = null;
    askNext();
  }

  function hearPairing(event: Extract<AppEvent, { kind: 'pairing' }>): void {
    const { id, step } = event;
    // Heard here too: the question may not be listening yet when its pairing fails.
    if (step.kind === 'failed' && id === active?.id) active.failure = step.reason;
    // One that fails while it waits its turn is never asked.
    if (step.kind === 'failed') later = later.filter((question) => question.id !== id);
    if (step.kind === 'failed' && id !== active?.id && left.delete(id)) sayFailed(step.reason);
    // Left after "Yes", or given up too late: it is shown as added all the same.
    if (step.kind === 'paired' && id !== active?.id && left.delete(id)) {
      paired = { name: invited[id] ?? step.name, first: screen === 'welcome' };
      if (screen === 'welcome') screen = 'home';
    }
    // An invitation by link is opened whenever its receiver likes: it takes over any screen.
    if (step.kind !== 'emojis' || !step.person || held.has(id) || left.has(id)) return;
    // Whose it is, by the name typed for it: two invitations may be out.
    const typed = stores.invitations.find((invitation) => invitation.id === id)?.nameHint;
    ask(asked(id, { ...step, peerName: typed ?? step.peerName }, true));
  }

  async function takeFiles(): Promise<void> {
    const taken = await api.takePendingFiles();
    if (taken.length === 0) return;
    files = [...(files ?? []), taken];
    // What came waits for Home: the first page and the two that stop the app stay.
    if (!['welcome', 'nokeyring', 'failed'].includes(screen)) screen = 'home';
  }

  function leaveHome(to: 'add' | 'settings'): void {
    if (paired && !paired.first) paired = null;
    resume = undefined;
    screen = to;
  }

  // "Settings…" of the macOS menu bar, which waits until `start` knows the screen. Only the screens
  // with a gear give way: not a missing keyring, a question or a device being added.
  let ready = false;
  // Nothing is drawn before it is known what there is: neither Home without devices nor the welcome.
  let known = $state(false);
  async function takeSettings(): Promise<void> {
    if (!ready || !(await api.takePendingSettings())) return;
    await tick();
    if (!active && ['welcome', 'home'].includes(screen)) gear()?.click();
  }

  const gear = () => document.querySelector<HTMLElement>(`[aria-label="${t('settings.title')}"]`);
  /** Settings over the first page: one's own relay is chosen before anything is joined. */
  let early = $state(false);
  // Home is read again, for what was changed, and the gear gets the focus back.
  let closed = $state(0);
  async function closeSettings(): Promise<void> {
    if (screen === 'settings') {
      screen = 'home';
      closed += 1;
    }
    early = false;
    await tick();
    gear()?.focus();
  }

  // A question under way stays, and so do the screens that come before Home.
  function noticeOpened(ask: boolean): void {
    if (ask) askAll();
    if (settings) void closeSettings();
    else if (screen === 'add' && !active) screen = 'home';
  }

  let locked = $state(false);
  /** Why the data does not open; none when trying again may do. */
  let stuck = $state<'lost' | 'unknown' | 'newer' | null>(null);
  /** Whether it is the keyring that stops the app: there is none, or it is `locked`. */
  function isKeyring(error: unknown): boolean {
    const code = (error as { code?: unknown } | null)?.code;
    locked = code === 'keyringLocked';
    return locked || code === 'noKeyring';
  }

  async function start(): Promise<void> {
    try {
      await api.device();
    } catch (error) {
      if (isKeyring(error)) {
        screen = 'nokeyring';
        known = true;
        ready = true;
        await takeSettings();
        return;
      }
      throw error;
    }
    await load();
    await loadInvitations();
    if (nothingYet()) screen = 'welcome';
    else if (['nokeyring', 'failed', 'stuck'].includes(screen)) screen = 'home';
    await takeNews();
    known = true;
    await takeFiles();
    ready = true;
    await takeSettings();
  }

  // A start that fails says so: a Home without devices would look as if all were lost.
  async function run(): Promise<void> {
    try {
      await start();
    } catch (error) {
      console.error(error);
      const code = (error as { code?: unknown } | null)?.code;
      if (code === 'keyMissing' || code === 'keyDamaged') stuck = 'lost';
      else stuck = code === 'json' ? 'unknown' : code === 'newer' ? 'newer' : null;
      screen = stuck || code === 'io' ? 'stuck' : 'failed';
    }
    known = true;
  }

  let opening = false;
  async function again(): Promise<void> {
    // The system may be asking for its password meanwhile.
    if (opening) return;
    opening = true;
    // `run` asks again, and says what is still wrong.
    await api.openAgain?.().catch(() => undefined);
    await run();
    opening = false;
  }

  // Rust writes notifications in the same language.
  $effect(() => {
    const locale = currentLocale();
    void api.setLanguage?.(locale, chosenLanguage() !== 'system');
  });

  // The window's title bar, dialogs and background.
  $effect(() => {
    void api.setTheme?.(theme.chosen);
  });

  // WebKit gives ⌘V to a page with no field in focus only when the page takes this.
  $effect(() => {
    const take = (event: Event) => event.preventDefault();
    window.addEventListener('beforepaste', take);
    return () => window.removeEventListener('beforepaste', take);
  });

  let quitting = $state(false);
  async function takeQuit(): Promise<void> {
    if (!(await api.takePendingQuit?.())) return;
    // The same order again is its answer.
    if (quitting) void quit();
    quitting = true;
  }

  onMount(() => {
    const asking = api.onEvent((event) => {
      if (event.kind === 'noticeOpened') noticeOpened(event.ask);
      if (event.kind === 'pairing') hearPairing(event);
    });
    // Listening first: files that arrive before that are still pending when `start` asks.
    const listening = api.onSendFiles(() => void takeFiles());
    const ordered = api.onOpenSettings(() => void takeSettings());
    void Promise.all([listening, ordered]).then(run);
    const stopping = api.onQuitAsked?.(() => void takeQuit());
    void stopping?.then(takeQuit);
    // Here, not in a screen: what is held leaves first. Rust quits by itself if this takes 2 s.
    const ending = api.onQuitRequested(() => void quit());
    return () => {
      asking();
      void stopping?.then((stop) => stop());
      void listening.then((stop) => stop());
      void ordered.then((stop) => stop());
      void ending.then((stop) => stop());
    };
  });
</script>

{#snippet confirm(question: Asked & { failure?: PairFailure })}
  <!-- Another question is another page: the answer to the one before is not its own. -->
  {#key question.id}
    <Confirm
      {...question}
      ondone={(name) => goHome(invited[question.id] ?? name)}
      onretry={retry}
      onclose={() => void leavePages()}
    />
  {/key}
{/snippet}

{#if !known}
  <!-- The window's own colour. -->
{:else if screen === 'nokeyring'}
  <NoKeyring {locked} onretry={() => void again()} />
{:else if screen === 'stuck'}
  <Stuck why={stuck} onretry={() => void again()} />
{:else if screen === 'failed'}
  <Screen title={t('pair.failed_other')}>
    {#snippet primary()}
      <BigButton onclick={() => void again()}>{t('confirm.try_again')}</BigButton>
    {/snippet}
  </Screen>
{:else if screen === 'welcome'}
  <!-- The first start has the whole window: there is no Home yet. -->
  {#if active}
    {@render confirm(active)}
  {:else}
    <div class={{ covered: early }} inert={early} aria-hidden={early || undefined}>
      <Welcome
        start={resume}
        onasked={ask}
        onclose={() => void leavePages()}
        onsettings={() => (early = true)}
      />
    </div>
    {#if early}
      <Settings first onback={() => void closeSettings()} />
    {/if}
  {/if}
{:else}
  <!-- Under Settings and the adding pages, where a wide window shows it. -->
  <div
    class={['under', { covered: settings || adding }]}
    inert={settings}
    aria-hidden={settings || undefined}
  >
    {#key closed}
      <Home
        {files}
        covered={settings || adding}
        ontaken={() => (files = undefined)}
        {paired}
        onadd={() => leaveHome('add')}
        oninvite={(name) => {
          leaveHome('add');
          resume = { page: 'way', name };
        }}
        onsettings={() => leaveHome('settings')}
      />
    {/key}
  </div>
  {#if settings}
    <Settings
      onback={() => void closeSettings()}
      onadd={() => {
        closed += 1;
        resume = undefined;
        screen = 'add';
      }}
    />
  {:else if adding}
    <Sheet label={t('home.add')}>
      {#if active}
        {@render confirm(active)}
      {:else}
        <AddDestination start={resume} onasked={ask} onclose={() => void leavePages()} />
      {/if}
    </Sheet>
  {/if}
{/if}

<!-- Over whatever screen is shown, except while pictures are being confirmed. -->
{#if !active && !['welcome', 'nokeyring', 'failed'].includes(screen)}
  <FirstSend />
{/if}

{#if quitting}
  <Quit onclose={() => (quitting = false)} />
{/if}

<style>
  /* A narrow window shows the page alone. */
  @media (max-width: 699.98px) {
    .covered {
      display: none;
    }
  }
</style>
