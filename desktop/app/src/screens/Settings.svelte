<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api } from '../lib/api';
  import type { Destination, Settings } from '../lib/api/types';
  import { chosenLanguage, t } from '../lib/i18n';
  import Quit from '../lib/ui/Quit.svelte';
  import Icon from '../lib/ui/Icon.svelte';
  import Row from '../lib/ui/Row.svelte';
  import Ended from './home/Ended.svelte';
  import About from './settings/About.svelte';
  import Advanced from './settings/Advanced.svelte';
  import Arrives from './settings/Arrives.svelte';
  import One from './settings/Destination.svelte';
  import Glyph from './settings/Glyph.svelte';
  import Group from './settings/Group.svelte';
  import { deviceOf, kind } from './settings/kind';
  import Name from './settings/Name.svelte';
  import Relay from './settings/Relay.svelte';
  import TheApp from './settings/TheApp.svelte';
  import { save } from './settings/save';

  interface Props {
    /** From the first page: only what makes sense before anything is joined. */
    first?: boolean;
    /** Closes the page. */
    onback?: () => void;
    onadd?: () => void;
  }

  const { first = false, onback, onadd }: Props = $props();

  /** The main page, the advanced one, or one destination by its id. */
  let view = $state<'main' | 'advanced' | { id: string }>('main');
  let deviceName = $state('');
  // Only Linux (1) can tell whether the screen is locked; elsewhere nothing acts by itself.
  let actsAlone = $state(false);
  let settings = $state<Settings | null>(null);
  let destinations = $state<Destination[]>([]);
  let naming = $state(false);
  /** The folder that was clicked. */
  let open = $state<string | null>(null);
  let quitting = $state(false);
  let language = $state(chosenLanguage());
  let box: HTMLElement | undefined = $state();
  /** The row of the main page that opened the page shown. */
  let opener: HTMLElement | null = null;

  /** One row per device, whatever it shares: first the ones of mine. */
  const devices = $derived.by(() => {
    const all: { first: Destination; folders: string[] }[] = [];
    for (const d of destinations) {
      let device = all.find((other) => deviceOf(other.first) === deviceOf(d));
      if (!device) all.push((device = { first: d, folders: [] }));
      if (d.folder) device.folders.push(d.folder);
    }
    const others = (row: { first: Destination }) => Number(row.first.kind === 'person');
    return all.sort((a, b) => others(a) - others(b));
  });
  const one = $derived.by(() => {
    const id = typeof view === 'object' ? view.id : null;
    return destinations.find((d) => d.id === id);
  });
  const sharedBy = (d: Destination) =>
    devices.find((device) => deviceOf(device.first) === deviceOf(d))?.folders;
  const main = $derived(view === 'main' || (view !== 'advanced' && !one));
  const title = $derived(
    view === 'advanced' ? t('settings.advanced') : (one?.name ?? t('settings.title')),
  );

  function readDestinations(): void {
    void api.destinations().then((list) => (destinations = list));
  }

  onMount(() => {
    box?.focus({ preventScroll: true });
    void api.device().then((device) => {
      deviceName = device.name;
      actsAlone = device.platform === 1;
    });
    void api.settings().then((value) => (settings = value));
    readDestinations();
    return api.onEvent((event) => {
      if (event.kind === 'destinations') readDestinations();
    });
  });

  async function show(next: 'advanced' | { id: string }): Promise<void> {
    opener = document.activeElement as HTMLElement | null;
    view = next;
    await tick();
    box?.scrollTo?.(0, 0);
    box?.focus({ preventScroll: true });
  }

  async function back(): Promise<void> {
    if (main) return onback?.();
    view = 'main';
    await tick();
    if (opener?.isConnected) opener.focus();
    else box?.focus();
  }

  function key(event: KeyboardEvent): void {
    if (event.key !== 'Escape' || event.defaultPrevented) return;
    // A folder left open on the hidden page does not take the key.
    if (main && open) open = null;
    else void back();
  }

  async function rename(name: string): Promise<void> {
    await api.setName(name);
    deviceName = name;
  }

  async function change(field: keyof Settings, value: boolean): Promise<void> {
    settings = await save(field, value);
  }
</script>

<!-- What is pasted here is not for the Home behind. -->
<svelte:window onkeydown={key} onpastecapture={(event) => event.stopPropagation()} />

{#snippet chevron()}
  <Icon name="chevron" />
{/snippet}

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="screen" onclick={(event) => event.target === event.currentTarget && onback?.()}>
  <main bind:this={box} tabindex="-1">
    <header>
      {#if !main}
        <button class="back" type="button" aria-label={t('common.back')} onclick={back}>
          <Icon name="back" />
        </button>
      {/if}
      <h1>{title}</h1>
      {#if main && onback}
        <button class="done" type="button" onclick={onback}>{t('common.done')}</button>
      {/if}
    </header>

    <!-- Kept while another page is shown, so that the focus goes back to its row. -->
    <div hidden={!main}>
      {#if first}
        <Relay first />
      {:else}
        <Group label={t('settings.this_computer')}>
          {#if naming}
            <Name value={deviceName} focus onsave={rename} ondone={() => (naming = false)} />
          {:else}
            <Row
              title={t('settings.name_label')}
              value={deviceName}
              trailing={chevron}
              onclick={() => (naming = true)}
            />
          {/if}
        </Group>

        {#if devices.length > 0}
          <Group label={t('settings.destinations')}>
            {#each devices as { first, folders } (deviceOf(first))}
              {#if first.ended}
                <Ended destination={first} />
              {:else}
                {#snippet leading()}
                  <Glyph destination={first} />
                {/snippet}
                <Row
                  title={first.name}
                  detail={[kind(first), ...folders].join(' · ')}
                  {leading}
                  trailing={chevron}
                  onclick={() => void show({ id: first.id })}
                />
              {/if}
            {/each}
          </Group>
        {/if}

        <Group>
          <Row title={t('home.add')} icon="plus" link onclick={() => onadd?.()} />
        </Group>

        <Arrives {open} onopen={(id) => (open = id)} {actsAlone} {settings} onchange={change} />
      {/if}

      <TheApp
        {first}
        {language}
        onlanguage={(code) => (language = code)}
        {settings}
        onchange={change}
      />

      {#if !first}
        <Group>
          <Row
            title={t('settings.advanced')}
            trailing={chevron}
            onclick={() => void show('advanced')}
          />
        </Group>

        <Group>
          <Row title={t('settings.quit')} link onclick={() => (quitting = true)} />
        </Group>
      {/if}
      <About />
    </div>

    {#if view === 'advanced'}
      <Advanced />
    {:else if one}
      <One
        destination={one}
        folders={sharedBy(one)}
        onrename={(name) =>
          (destinations = destinations.map((d) =>
            deviceOf(d) === deviceOf(one) ? { ...d, name } : d,
          ))}
        onremoved={() => {
          destinations = destinations.filter((d) => deviceOf(d) !== deviceOf(one));
          view = 'main';
          void tick().then(() => box?.focus());
        }}
      />
    {/if}
  </main>
</div>

{#if quitting}
  <Quit onclose={() => (quitting = false)} />
{/if}

<style>
  .screen {
    min-height: 100vh;
    background: var(--hf-page);
  }

  main {
    container-type: inline-size;
    padding-bottom: var(--hf-s5);
  }

  main:focus {
    outline: none;
  }

  /* From 700 wide: a box over Home. */
  @media (min-width: 700px) {
    .screen {
      position: fixed;
      inset: 0;
      z-index: 1;
      display: grid;
      place-items: center;
      min-height: 0;
      background: var(--hf-scrim);
    }

    main {
      width: 33.75rem;
      max-width: calc(100% - 1.5rem);
      height: calc(100% - 2 * min(4rem, 5vh));
      overflow-y: auto;
      background: var(--hf-page);
      border: 1px solid var(--hf-line);
      border-radius: 1.375rem;
    }
  }

  header {
    display: grid;
    grid-template-columns: minmax(3rem, 1fr) auto minmax(3rem, 1fr);
    align-items: center;
    gap: var(--hf-s2);
    min-height: 4rem;
    padding: var(--hf-s2) var(--hf-s2) 0;
  }

  header button {
    display: grid;
    place-items: center;
    min-width: 3rem;
    height: 3rem;
    font: var(--hf-button);
    color: var(--hf-sky);
    background: none;
    border: 0;
    border-radius: var(--hf-radius-s);
    cursor: pointer;
  }

  header button:hover {
    background: var(--hf-sky-tint);
  }

  .back {
    grid-area: 1 / 1;
    justify-self: start;
  }

  .done {
    grid-area: 1 / 3;
    justify-self: end;
    padding: 0 var(--hf-s3);
  }

  h1 {
    grid-area: 1 / 2;
    min-width: 0;
    margin: 0;
    font: 600 1.125rem/1.5rem var(--font);
    text-align: center;
    overflow-wrap: anywhere;
  }

  /* In rem: the header stacks when the text is large, not only when the window is narrow. */
  @container (max-width: 20rem) {
    header {
      display: flex;
      flex-direction: column;
      align-items: stretch;
    }

    header button {
      align-self: flex-start;
    }

    .done {
      order: -1;
      align-self: flex-end;
    }

    h1 {
      text-align: start;
    }
  }
</style>
