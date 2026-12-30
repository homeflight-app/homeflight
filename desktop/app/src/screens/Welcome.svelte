<script lang="ts">
  import AddDestination from './AddDestination.svelte';
  import type { Asked, Start } from './pair/flow';

  interface Props {
    start?: Start;
    onasked?: (asked: Asked) => void;
    /** A link was copied: Home has something to say now. */
    onclose?: () => void;
    onsettings?: () => void;
  }

  const { start, onasked, onclose, onsettings }: Props = $props();
</script>

<!-- The first start is the same pages with another title. -->
<AddDestination first {start} {onasked} {onclose} {onsettings} />
