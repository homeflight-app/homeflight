<script lang="ts">
  import { t } from '../../lib/i18n';
  import Failed from './Failed.svelte';

  interface Props {
    value: string;
    focus?: boolean;
    onsave: (name: string) => Promise<unknown>;
    /** Called when the field is left, saved or not. */
    ondone?: () => void;
  }

  const { value, focus = false, onsave, ondone }: Props = $props();

  // Follows `value` until the user types.
  let draft = $derived(value);
  let cancelled = false;
  let failed = $state(false);

  // An empty or too long name restores the old one.
  async function leave(): Promise<void> {
    const name = draft.trim();
    const length = new TextEncoder().encode(name).length;
    failed = false;
    if (!cancelled && length >= 1 && length <= 64 && name !== value) {
      try {
        await onsave(name);
      } catch {
        failed = true;
        draft = value;
      }
    } else draft = value;
    cancelled = false;
    ondone?.();
  }

  function key(event: KeyboardEvent): void {
    if (event.key !== 'Enter' && event.key !== 'Escape') return;
    event.preventDefault();
    cancelled = event.key === 'Escape';
    (event.currentTarget as HTMLInputElement).blur();
  }

  const select = (node: HTMLInputElement) => {
    if (focus) node.select();
    if (focus) node.focus();
  };
</script>

<label class="field">
  <span>{t('settings.name_label')}</span>
  <input
    type="text"
    autocomplete="off"
    bind:value={draft}
    {@attach select}
    onblur={leave}
    onkeydown={key}
  />
</label>
{#if failed}
  <Failed />
{/if}

<style>
  /* A row that is being written in: the same tile, with a `sky` edge while it has the focus. */
  .field {
    display: flex;
    flex-direction: column;
    min-height: 3.5rem;
    padding: var(--hf-s2) 0.875rem;
    background: var(--hf-row);
    border-radius: 1rem;
  }

  .field:focus-within {
    outline: var(--focus-width) solid var(--focus);
    outline-offset: 2px;
  }

  span {
    font: var(--hf-note);
    color: var(--hf-ink2);
  }

  input {
    width: 100%;
    min-height: 2rem;
    padding: 0;
    font: var(--hf-body);
    font-weight: 500;
    color: var(--hf-ink);
    background: none;
    border: 0;
  }

  input:focus-visible {
    outline: none;
  }
</style>
