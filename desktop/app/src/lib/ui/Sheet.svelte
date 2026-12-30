<script lang="ts">
  import { onMount } from 'svelte';
  import type { Snippet } from 'svelte';

  /** A page over Home: the whole window when it is narrow, a card as tall as its content from 700. */
  const { label, children }: { label: string; children: Snippet } = $props();

  let dialog: HTMLDialogElement | undefined = $state();

  onMount(() => {
    const shown = dialog!;
    const opener = document.activeElement as HTMLElement | null;
    let closing = false;
    const show = () => {
      if (typeof shown.showModal !== 'function') shown.setAttribute('open', '');
      else if (!shown.open) shown.showModal();
    };
    // Escape belongs to the page inside; a browser may close the dialog all the same.
    const reopen = () => !closing && show();
    shown.addEventListener('close', reopen);
    show();
    // Itself, not its first button: a stray Enter answers nothing.
    shown.focus();
    return () => {
      closing = true;
      shown.removeEventListener('close', reopen);
      shown.close?.();
      queueMicrotask(() => {
        if (opener?.isConnected && document.activeElement === document.body) opener.focus();
      });
    };
  });
</script>

<dialog
  bind:this={dialog}
  class="sheet"
  aria-label={label}
  tabindex="-1"
  oncancel={(event) => event.preventDefault()}
>
  {@render children()}
</dialog>

<style>
  .sheet {
    width: 100%;
    max-width: 100%;
    height: 100%;
    max-height: 100%;
    margin: 0;
    padding: 0;
    font: inherit;
    color: var(--hf-ink);
    background: var(--hf-paper);
    border: 0;
  }

  .sheet[open] {
    display: flex;
    flex-direction: column;
  }

  .sheet:focus {
    outline: none;
  }

  .sheet::backdrop {
    background: var(--hf-scrim);
  }

  .sheet > :global(main) {
    flex: 1 0 auto;
    width: 100%;
  }

  @media (min-width: 700px) {
    .sheet {
      width: 33.75rem;
      max-width: calc(100% - 2rem);
      height: fit-content;
      max-height: calc(100% - 70px);
      margin: auto;
      border-radius: 1.375rem;
      border: 1px solid var(--hf-line);
    }
  }
</style>
