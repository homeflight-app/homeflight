<script lang="ts">
  import { t } from '../../lib/i18n';
  import type { Invitation } from '../../lib/api/types';
  import Sheet from '../../lib/ui/Sheet.svelte';
  import InvitePerson from '../InvitePerson.svelte';

  /** A computer has no share sheet: "Send again" is the page that copies the link, once more. */
  const { invitation, onclose }: { invitation: Invitation; onclose: () => void } = $props();
</script>

<Sheet label={t('invite.copy_title', { name: invitation.nameHint })}>
  <!-- Its link is made already, so nothing can fail here. -->
  <InvitePerson
    name={invitation.nameHint}
    link={invitation.link}
    onfail={onclose}
    onback={onclose}
    ondone={onclose}
  />
</Sheet>
