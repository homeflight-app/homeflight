<svelte:options namespace="svg" />

<script lang="ts">
  import { DARK, LIGHT, SILHOUETTE } from './bird';
</script>

<!-- The files are ours and hold only shapes. -->
<!-- eslint-disable svelte/no-at-html-tags -->
<g class="day">{@html LIGHT}</g>
<g class="night">{@html DARK}</g>
<g class="flat">{@html SILHOUETTE}</g>

<style>
  .night,
  .flat,
  :global(:root:is([data-theme='dark'], [data-theme='night'])) .day {
    display: none;
  }

  :global(:root:is([data-theme='dark'], [data-theme='night'])) .night {
    display: inline;
  }

  /* The system's colours: one shape, in the text colour. */
  @media (forced-colors: active) {
    .day,
    .night,
    :global(:root:is([data-theme='dark'], [data-theme='night'])) .night {
      display: none;
    }

    .flat {
      display: inline;
      color: CanvasText;
    }
  }
</style>
