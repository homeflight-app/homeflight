<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import { t } from '../../lib/i18n';
  import {
    failed,
    HOMEFLIGHT,
    isHomeflight,
    kept,
    leaveRelay,
    parsed,
    readRelay,
    relay,
    trying,
    tryRelay,
    typable,
    WORD,
  } from '../../lib/relay.svelte';
  import BigButton from '../../lib/ui/BigButton.svelte';
  import Icon from '../../lib/ui/Icon.svelte';
  import Row from '../../lib/ui/Row.svelte';
  import Group from './Group.svelte';

  /** Before the first pairing: with none of one's own yet, going on uses Homeflight's. */
  const { first = false }: { first?: boolean } = $props();

  const ASK_MS = 5000;

  // Something is joined since: nobody goes on to anything.
  // svelte-ignore state_referenced_locally
  if (!first && relay.said === 'relay.silent_first') leaveRelay(false);

  /** Undefined until it is read; null when the engine does not call yet. */
  let connected = $state<boolean | null>();
  const name = $derived(relay.own ?? t('app.name'));
  // A try still under way, or that failed with Settings closed, is found where it was left.
  let open = $state(trying() || failed());
  // These two follow the relay in use until the user chooses or types.
  let other = $derived(!!(relay.own ?? relay.tried));
  let address = $derived(relay.tried ?? typable(relay.own ?? kept() ?? ''));
  const wrong = $derived(failed() || relay.said === 'settings.bad_address');

  let asking: ReturnType<typeof setInterval> | undefined;

  /** Now, and again and again: the relay comes and goes while the page is open. */
  async function read(): Promise<void> {
    clearInterval(asking);
    asking = setInterval(() => {
      void api.diagnostics().then((now) => {
        connected = now.relayConnected;
        // The row says it is not: nothing under it says the contrary.
        if (connected === false && relay.said === 'relay.changed') relay.said = '';
      });
    }, ASK_MS);
    await readRelay();
    connected = (await api.diagnostics()).relayConnected;
  }

  async function use(url: URL): Promise<void> {
    await tryRelay(url, first);
    // Homeflight's may be the one typed; another that fails stays on screen, to be put right.
    if (!failed()) {
      other = relay.own !== null;
      // It has just answered; the engine's own connection takes a moment more.
      connected = true;
    } else other ||= relay.own !== null;
  }

  function choose(event: MouseEvent, another: boolean): void {
    if (trying()) return event.preventDefault();
    relay.said = '';
    other = another;
    if (!another && relay.own) void use(HOMEFLIGHT);
  }

  function submit(event: SubmitEvent): void {
    event.preventDefault();
    const typed = address.trim();
    if (!other || !typed || trying()) return;
    const url = parsed(typed.includes('://') ? typed : `https://${typed}`);
    // Chromium takes a space in a host, and writes it "%20".
    if (url?.protocol === 'https:' && !url.hostname.includes('%') && !WORD.test(typed))
      void use(isHomeflight(url) ? HOMEFLIGHT : url);
    else relay.said = 'settings.bad_address';
  }

  onMount(() => {
    void read();
    return () => {
      clearInterval(asking);
      leaveRelay(first);
    };
  });
</script>

{#snippet chevron()}
  <Icon name="chevron" />
{/snippet}
{#snippet homeflight()}
  <input type="radio" name="relay" checked={!other} onclick={(event) => choose(event, false)} />
{/snippet}
{#snippet another()}
  <input type="radio" name="relay" checked={other} onclick={(event) => choose(event, true)} />
{/snippet}

<Group>
  <Row
    title={t('relay.title')}
    value={typeof connected === 'boolean'
      ? t('relay.value', {
          name,
          state: t(connected ? 'relay.connected' : 'settings.not_connected'),
        })
      : connected === null
        ? name
        : undefined}
    trailing={chevron}
    expanded={open}
    onclick={() => (open = !open)}
  />
  {#if open}
    <form aria-label={t('relay.title')} onsubmit={submit} novalidate>
      <p>{t('relay.what')}</p>
      <Row
        title={t('app.name')}
        detail={`${t('relay.recommended')} · ${HOMEFLIGHT.hostname}`}
        leading={homeflight}
        toggles
      />
      <Row title={t('relay.other')} detail={t('relay.other_sub')} leading={another} toggles />
      {#if other}
        <label>
          {t('relay.address')}
          <input
            type="url"
            autocomplete="off"
            placeholder="https://…"
            bind:value={address}
            oninput={() => trying() || (relay.said = '')}
          />
        </label>
        <BigButton variant="plain" type="submit" disabled={trying() || !address.trim()}>
          {t('relay.connect')}
        </BigButton>
      {/if}
      <!-- There before what it says, or a screen reader may not say it. -->
      <p class={{ wrong }} aria-live="polite">{relay.said && t(relay.said, { name })}</p>
    </form>
  {/if}
</Group>

<style>
  form {
    display: flex;
    flex-direction: column;
    padding-bottom: var(--hf-s2);
  }

  p,
  label {
    margin: 0 0.875rem;
    font: var(--hf-note);
    color: var(--hf-ink2);
  }

  p:not(:empty) {
    padding: var(--hf-s2) 0;
  }

  .wrong {
    color: var(--hf-fail);
  }

  input[type='url'] {
    width: 100%;
    min-height: 3.25rem;
    margin-top: var(--hf-s1);
    padding: 0 var(--hf-s3);
    font: var(--hf-body);
    color: var(--hf-ink);
    background: var(--hf-field);
    border: 1px solid var(--hf-edge);
    border-radius: var(--hf-radius-s);
  }

  /* Its word starts where the field does. */
  form > :global(.big-button) {
    align-self: flex-start;
    margin-inline-start: calc(0.875rem - var(--hf-quiet-pad));
  }
</style>
