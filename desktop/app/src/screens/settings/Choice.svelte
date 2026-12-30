<script lang="ts">
  import Icon from '../../lib/ui/Icon.svelte';

  interface Props {
    label: string;
    value: string;
    options: { code: string; name: string }[];
    onchange: (code: string) => void;
  }

  const { label, value, options, onchange }: Props = $props();

  const chosen = $derived(options.find((option) => option.code === value)?.name);
</script>

<!-- A menu on its row: the system's own list. It lies unseen over the whole row, so that a click
     anywhere opens it. -->
<label class="choice">
  <span>{label}</span>
  <span class="pick" aria-hidden="true">{chosen}<Icon name="chevron" /></span>
  <select aria-label={label} {value} onchange={(event) => onchange(event.currentTarget.value)}>
    {#each options as option (option.code)}
      <option value={option.code}>{option.name}</option>
    {/each}
  </select>
</label>

<style>
  .choice {
    position: relative;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0 var(--hf-s3);
    min-height: 3.5rem;
    padding: var(--hf-s1) 0.875rem;
    cursor: pointer;
  }

  .choice:hover > span:first-child {
    color: var(--hf-sky);
  }

  .choice:focus-within:has(select:focus-visible) {
    outline: var(--focus-width) solid var(--focus);
    outline-offset: 2px;
    border-radius: var(--hf-radius-s);
  }

  .pick {
    display: flex;
    flex: 0 1 auto;
    gap: var(--hf-s2);
    align-items: center;
    max-width: 100%;
    min-width: 0;
    margin-inline-start: auto;
    color: var(--hf-ink2);
    text-align: end;
  }

  select {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    font: var(--hf-body);
    border: 0;
    opacity: 0;
    cursor: pointer;
  }

  option {
    color: var(--hf-ink);
    background: var(--hf-row);
  }

  @media (max-width: 20rem) {
    .choice {
      padding-inline: var(--hf-s2);
    }
  }
</style>
