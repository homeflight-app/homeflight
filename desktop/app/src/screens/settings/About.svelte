<script lang="ts">
  import { version } from '../../../src-tauri/tauri.conf.json';
  import { api } from '../../lib/api';
  import { t } from '../../lib/i18n';
  import Failed from './Failed.svelte';

  let failed = $state(false);

  async function open(page: 'privacy' | 'terms'): Promise<void> {
    failed = false;
    await api.openPage(page).catch(() => (failed = true));
  }
</script>

<!-- Only to be read: no block, so that it does not look like a setting. The two are links that the system opens. -->
<p>
  <span>{t('settings.version', { version })}</span>
  <button type="button" role="link" onclick={() => void open('privacy')}>
    {t('settings.privacy')}
  </button>
  <button type="button" role="link" onclick={() => void open('terms')}>
    {t('settings.terms')}
  </button>
</p>
{#if failed}
  <Failed />
{/if}

<style>
  p {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0 var(--hf-s4);
    margin: var(--hf-s4) var(--hf-s4) 0;
    font: var(--hf-note);
    color: var(--hf-ink2);
  }

  button {
    min-height: 2.5rem;
    padding: 0;
    font: inherit;
    color: inherit;
    text-align: start;
    text-decoration: underline;
    text-underline-offset: 0.2em;
    background: none;
    border: 0;
    border-radius: var(--hf-radius-s);
    cursor: pointer;
  }

  button:hover {
    color: var(--hf-sky);
  }
</style>
