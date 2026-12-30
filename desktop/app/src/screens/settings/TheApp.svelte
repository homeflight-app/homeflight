<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../../lib/api';
  import type { Settings } from '../../lib/api/types';
  import { chooseLanguage, languages, t } from '../../lib/i18n';
  import { chooseTheme, theme, type Theme } from '../../lib/theme.svelte';
  import ClearDialog from '../home/ClearDialog.svelte';
  import { ended } from '../home/rows';
  import Choice from './Choice.svelte';
  import Group from './Group.svelte';
  import Toggle from './Toggle.svelte';

  interface Props {
    /** Only how it looks and speaks: nothing is joined yet. */
    first?: boolean;
    /** The language chosen in this run; kept by the parent. */
    language: string;
    onlanguage: (code: string) => void;
    settings: Settings | null;
    onchange: (field: keyof Settings, value: boolean) => Promise<unknown>;
  }

  const { first, language, onlanguage, settings, onchange: change }: Props = $props();

  // Undefined until the system says; null when it cannot be changed, and then there is no row.
  let startsWithComputer = $state<boolean | null | undefined>(undefined);

  onMount(
    () =>
      void api.autostart().then(
        (value) => (startsWithComputer = value),
        () => (startsWithComputer = null),
      ),
  );

  async function autostart(value: boolean): Promise<void> {
    await api.setAutostart(value);
    startsWithComputer = value;
  }

  let asking = $state(false);

  /** Off, what ended leaves the list for good: it is asked first, and the switch goes back meanwhile. */
  async function keepHistory(value: boolean): Promise<void> {
    if (!value && (await api.transfers()).some(ended)) {
      asking = true;
      throw new Error('asked first');
    }
    await change('keepHistory', value);
  }

  function chooseOne(code: string): void {
    onlanguage(code);
    chooseLanguage(code);
  }
</script>

{#snippet speaks()}
  <Choice
    label={t('settings.language')}
    value={language}
    options={[{ code: 'system', name: t('settings.language_system') }, ...languages]}
    onchange={chooseOne}
  />
{/snippet}

<Group label={t('settings.app')}>
  <!-- From the first page, the order of the three apps. -->
  {#if first}{@render speaks()}{/if}
  <Choice
    label={t('settings.theme')}
    value={theme.chosen}
    options={[
      { code: 'system', name: t('settings.theme_system') },
      { code: 'light', name: t('settings.theme_light') },
      { code: 'dark', name: t('settings.theme_dark') },
      { code: 'night', name: t('settings.theme_night') },
    ]}
    onchange={(code) => chooseTheme(code as Theme)}
  />
  {#if !first}
    {@render speaks()}
    {#if startsWithComputer !== null}
      <Toggle
        title={t('settings.start_with_computer')}
        value={startsWithComputer ?? null}
        onchange={autostart}
      />
    {/if}
    <Toggle
      title={t('settings.keep_history')}
      detail={t('settings.keep_history_detail')}
      value={settings?.keepHistory ?? null}
      onchange={keepHistory}
    />
  {/if}
</Group>

{#if asking}
  <ClearDialog onyes={() => change('keepHistory', false)} onclose={() => (asking = false)} />
{/if}
