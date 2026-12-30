<script lang="ts">
  import { onMount } from 'svelte';
  import type { Snippet } from 'svelte';
  import { deaf } from './deaf';

  interface Props {
    title: string;
    text?: string;
    buttons?: Snippet;
    onclose?: () => void;
    /** Focuses the dialog itself, so that a stray Enter answers nothing. */
    focusSelf?: boolean;
    /** It opens by itself: its buttons are deaf at first. */
    sudden?: boolean;
    /**
     * A yes or no: the filled button is written first, and stays first when the buttons stack. Side
     * by side it goes last. The focus starts on the other one.
     */
    question?: boolean;
  }

  const {
    title,
    text,
    buttons,
    onclose,
    focusSelf = false,
    sudden = false,
    question = false,
  }: Props = $props();
  let dialog: HTMLDialogElement | undefined = $state();

  onMount(() => {
    if (!dialog) return;
    const opener = document.activeElement as HTMLElement | null;
    if (typeof dialog.showModal === 'function') {
      if (!dialog.open) dialog.showModal();
    } else {
      dialog.setAttribute('open', '');
    }
    if (focusSelf) {
      dialog.focus();
      // The browser went to the first button: with large text the question was out of sight.
      dialog.scrollTop = 0;
    }
    if (question) arrange(dialog);
    const shown = dialog;
    // Gone by its caller, not by Escape: the focus still goes back to what opened it.
    return () => {
      shown.close?.();
      queueMicrotask(() => {
        if (opener?.isConnected && document.activeElement === document.body) opener.focus();
      });
    };
  });

  // The nodes move, not only their places: Tab follows what is seen.
  function arrange(shown: HTMLDialogElement): void {
    const [filled, other] = shown.querySelectorAll<HTMLElement>('.buttons > button');
    if (!filled || !other) return;
    if (filled.offsetTop === other.offsetTop) other.after(filled);
    other.focus();
  }

  function close() {
    if (!dialog || !dialog.open) return;
    if (typeof dialog.close === 'function') dialog.close();
    else dialog.removeAttribute('open');
    onclose?.();
  }

  function cancel(event: Event) {
    event.preventDefault();
    close();
  }

  function keydown(event: KeyboardEvent) {
    if (event.key !== 'Escape') return;
    event.preventDefault();
    // The screen behind has its own Escape.
    event.stopPropagation();
    close();
  }
</script>

<dialog
  bind:this={dialog}
  class="dialog"
  aria-label={title}
  tabindex={focusSelf ? -1 : undefined}
  oncancel={cancel}
  onkeydown={keydown}
>
  <h2>{title}</h2>
  {#if text}
    <p>{text}</p>
  {/if}
  {#if buttons}
    <div class="buttons" {@attach sudden && deaf}>{@render buttons()}</div>
  {/if}
</dialog>

<style>
  /* Focused by itself, never by the user: its buttons show the ring. */
  .dialog:focus {
    outline: none;
  }

  .dialog {
    width: min(27.5rem, calc(100% - 2rem));
    padding: 1.375rem var(--hf-s4) 1.125rem;
    font: var(--hf-body);
    color: var(--hf-ink);
    background: var(--hf-row);
    border: 1px solid var(--hf-line);
    border-radius: 1.375rem;
  }

  .dialog::backdrop {
    background: var(--hf-scrim);
  }

  h2 {
    margin: 0 0 var(--hf-s3);
    font: var(--hf-say2);
    letter-spacing: -0.012em;
    text-wrap: balance;
  }

  p {
    margin: 0 0 var(--hf-s3);
    color: var(--hf-ink2);
  }

  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: var(--hf-s2);
    justify-content: flex-end;
    margin-top: 1.125rem;
  }

  @media (max-width: 20rem) {
    .dialog {
      width: calc(100% - 1rem);
      max-width: none;
    }

    h2 {
      font-size: 1.25rem;
    }

    .buttons {
      flex-direction: column;
      align-items: stretch;
    }
  }
</style>
