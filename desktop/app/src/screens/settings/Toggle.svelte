<script lang="ts">
  import Row from '../../lib/ui/Row.svelte';

  interface Props {
    title: string;
    detail?: string;
    /** null until it is read. */
    value: boolean | null;
    /** Saves at once; the switch goes back when this fails. */
    onchange: (value: boolean) => Promise<unknown>;
  }

  const { title, detail, value, onchange }: Props = $props();

  async function flip(event: Event): Promise<void> {
    const input = event.currentTarget as HTMLInputElement;
    const next = input.checked;
    try {
      await onchange(next);
    } catch {
      input.checked = !next;
    }
  }
</script>

<Row {title} {detail} toggles>
  {#snippet trailing()}
    <input
      type="checkbox"
      role="switch"
      aria-label={title}
      checked={value ?? false}
      disabled={value === null}
      onchange={flip}
    />
  {/snippet}
</Row>
