<script lang="ts">
  import { t } from '../../lib/i18n';
  import BigButton from '../../lib/ui/BigButton.svelte';
  import type { Failure } from './flow';
  import Page from './Page.svelte';

  interface Props {
    failure: Failure;
    /** What failed was a link, not a code. */
    link?: boolean;
    onretry: () => void;
    /** Back to Home, or to the first page. */
    onclose: () => void;
    /** The arrow, when it does not lead out. */
    onback?: () => void;
  }

  const { failure, link = false, onretry, onclose, onback }: Props = $props();

  // One shape: a title, one line and one button.
  const shape = $derived.by((): { title: string; line?: string; close?: boolean } => {
    const used = failure === 'used' || failure === 'expired';
    if (used && link) {
      return { title: 'pair.failed_link', line: 'pair.failed_link_text', close: true };
    }
    if (used) return { title: 'pair.failed_code', line: 'pair.failed_code_text' };
    if (failure === 'stale') return { title: 'pair.failed_code' };
    if (failure === 'refused') {
      return { title: 'pair.failed_refused', line: 'pair.failed_refused_text' };
    }
    if (failure === 'timeout') {
      return { title: 'pair.failed_timeout', line: 'pair.failed_timeout_text' };
    }
    if (failure === 'already') return { title: 'pair.failed_already', close: true };
    if (failure === 'offline') return { title: 'home.offline', line: 'pair.offline_text' };
    if (failure === 'tooMany') {
      return { title: 'invite.too_many', line: 'invite.too_many_text', close: true };
    }
    return { title: 'pair.failed_other' };
  });
</script>

<Page onback={onback ?? onclose}>
  <h1>{t(shape.title)}</h1>
  {#if shape.line}
    <p class="sub">{t(shape.line)}</p>
  {/if}
  {#snippet pin()}
    <BigButton onclick={shape.close ? onclose : onretry}>
      {t(shape.close ? 'common.close' : 'confirm.try_again')}
    </BigButton>
  {/snippet}
</Page>
