<script lang="ts">
  import { onMount } from 'svelte';
  import { t } from '../../lib/i18n';
  import { qrSvg } from '../../lib/qr';
  import BigButton from '../../lib/ui/BigButton.svelte';
  import type { Asked, Failure } from './flow';
  import Page from './Page.svelte';
  import { TwoDoors } from './twoDoors.svelte';

  interface Props {
    /** Who is invited; without it the code is for a device of one's own. */
    person?: string;
    onasked: (asked: Asked) => void;
    onfail: (failure: Failure) => void;
    onback?: () => void;
    /** To type the other device's numbers instead. */
    ontype?: () => void;
  }

  const { person, onasked, onfail, onback, ontype }: Props = $props();

  // One page is one person's: it is made again for another.
  // svelte-ignore state_referenced_locally
  const doors = new TwoDoors(
    person,
    (found) => onasked(found),
    (why) => onfail(why),
  );
  const digits = $derived(doors.code?.replace(/(\d{3})(?=\d)/g, '$1 ') ?? '');
  const title = $derived(
    person === undefined ? t('add.show_title') : t('invite.here_title', { name: person }),
  );

  onMount(() => doors.start());
</script>

<Page {onback}>
  <h1>{title}</h1>
  <p class="sub">{t(person === undefined ? 'add.other_open' : 'invite.here_text')}</p>
  {#if !doors.noDrawing}
    <div class="qr" role="img" aria-label={title}>
      {#if doors.link}
        <!-- qrSvg returns only fixed tags, fills and numeric module coordinates -->
        <!-- eslint-disable-next-line svelte/no-at-html-tags -->
        {@html qrSvg(doors.link)}
      {/if}
    </div>
  {/if}
  {#if !doors.alone}
    <p class="sub centre">{t(person === undefined ? 'add.or_numbers' : 'invite.or_numbers')}</p>
    <p class="nine">{digits}</p>
  {/if}
  {#if !doors.link && !doors.code}
    <p class="sub centre" role="status">{t('phone.connecting')}</p>
  {/if}
  {#snippet pin()}
    {#if ontype}
      <BigButton variant="plain" onclick={ontype}>{t('add.type_numbers')}</BigButton>
    {/if}
  {/snippet}
</Page>
