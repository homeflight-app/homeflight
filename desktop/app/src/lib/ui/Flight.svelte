<script lang="ts">
  import type { SendState } from '../api/types';
  import { t } from '../i18n';
  import { CENTRE } from './bird';
  import Bird from './Bird.svelte';
  import { angle, arc, baseline, kind, onwards, point } from './flight';

  interface Props {
    from: string;
    to: string;
    state: SendState;
    offline?: boolean;
    onleft?: () => void;
  }

  const { from, to, state: send, offline = false, onleft }: Props = $props();

  const STILL_MS = 1500;
  const FADE_MS = 600;

  const flight = $derived(offline && !['done', 'fail'].includes(kind(send)) ? 'off' : kind(send));
  const done = $derived(flight === 'done');

  // It never goes back: a send that waits for its answer has flown already.
  let last = 0.06;
  const at = $derived((last = onwards(send, last, offline)));
  // The width of the place it is drawn in; 320 until it has one.
  let measured = $state(0);
  function measure(node: HTMLElement) {
    measured = node.clientWidth;
    // Not there under the unit tests, which have no widths to watch.
    if (typeof ResizeObserver === 'undefined') return;
    const watch = new ResizeObserver(() => (measured = node.clientWidth));
    watch.observe(node);
    return () => watch.disconnect();
  }
  const width = $derived(measured || 320);
  const base = $derived(baseline(width));
  const bird = $derived({ ...point(at, width), angle: angle(at, width) });
  /** The two strokes of a failure, after the bird. */
  const cut = $derived(point(Math.min(0.97, at + 28 / width + 0.03), width));
  const percent = $derived(Math.max(0, Math.round(((at - 0.06) / 0.88) * 100)));

  let leaving = $state(false);
  let gone = $state(false);

  $effect(() => {
    if (!done) return;
    const still = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    let fade: ReturnType<typeof setTimeout> | undefined;
    const rest = setTimeout(() => {
      leaving = true;
      fade = setTimeout(
        () => {
          gone = true;
          onleft?.();
        },
        still ? 0 : FADE_MS,
      );
    }, STILL_MS);
    return () => {
      clearTimeout(rest);
      clearTimeout(fade);
      leaving = false;
      gone = false;
    };
  });
</script>

{#if !gone}
  <div
    class={['flight', flight, { leaving }]}
    role="progressbar"
    aria-label={t('flight.label', { from, to })}
    aria-valuemin="0"
    aria-valuemax="100"
    aria-valuenow={done ? 100 : flight === 'go' ? percent : undefined}
  >
    <div class="drawing" {@attach measure}>
      <svg
        viewBox="0 0 {width} {base + 12}"
        height={base + 12}
        aria-hidden="true"
        focusable="false"
      >
        <path class="ahead" d={arc(width)} />
        {#if flight !== 'off'}
          <path
            class="flown"
            d={arc(width)}
            pathLength="100"
            style:stroke-dasharray="{100 * at} 100"
          />
        {/if}
        <circle class="start" cx="16" cy={base} r="5" />
        <circle class="end" cx={width - 16} cy={base} r="5" />
        {#if flight === 'needs'}
          <circle class="halo" cx={width - 16} cy={base} r="10" />
        {/if}
        {#if flight === 'fail'}
          <path class="cuts" d="M{cut.x} {cut.y - 9}l6 18M{cut.x + 9} {cut.y - 9}l6 18" />
        {/if}
        <g class="bird" style:transform="translate({bird.x}px, {bird.y}px) rotate({bird.angle}deg)">
          <!-- 34 wide at any length of the line, centred on the point. -->
          <g transform="scale(0.0876) translate({-CENTRE.x} {-CENTRE.y})"><Bird /></g>
        </g>
      </svg>
    </div>
    <div class="names" aria-hidden="true">
      <span>{from}</span>
      <span>{to}</span>
    </div>
  </div>
{/if}

<style>
  .flight {
    --move: 400ms;
    margin: 0.625rem var(--home-margin, var(--hf-s4)) var(--hf-s2);
    color: var(--hf-sky);
    transition: opacity var(--hf-fade) ease;
  }

  .done {
    --move: var(--hf-land-time);
  }

  .leaving {
    opacity: 0;
  }

  svg {
    display: block;
    width: 100%;
    overflow: visible;
  }

  path,
  circle {
    stroke-linecap: round;
  }

  .ahead,
  .flown,
  .cuts,
  .halo {
    fill: none;
  }

  .ahead {
    stroke: var(--hf-arc);
    stroke-width: 2;
    stroke-dasharray: 3.6 6.7;
  }

  .flown {
    stroke: currentColor;
    stroke-width: 2.5;
    transition: stroke-dasharray var(--move) ease-out;
  }

  .cuts {
    stroke: var(--hf-fail);
    stroke-width: 2.5;
  }

  .start {
    fill: currentColor;
  }

  .end {
    fill: var(--hf-paper);
    stroke: currentColor;
    stroke-width: 2;
  }

  /* A dashed ring is who is missing. */
  .wait .end {
    stroke: var(--hf-edge);
    stroke-dasharray: 2 2.4;
  }

  .off .start {
    fill: var(--hf-paper);
    stroke: var(--hf-edge);
    stroke-width: 2;
    stroke-dasharray: 2 2.4;
  }

  .off .end,
  .fail .end {
    stroke: var(--hf-edge);
  }

  .needs .end,
  .done .end {
    fill: currentColor;
  }

  .halo {
    stroke: currentColor;
    stroke-width: 1.5;
    opacity: 0.45;
  }

  .bird {
    transition: transform var(--move) ease-out;
  }

  .names {
    display: flex;
    justify-content: space-between;
    gap: var(--hf-s4);
    margin-top: 2px;
    font-size: 0.8125rem;
    line-height: 1.0625rem;
    color: var(--hf-ink2);
  }

  .names span {
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  /* A long destination name gives way; "this computer" stays whole. */
  .names span:first-child {
    flex-shrink: 0;
    max-width: 50%;
  }

  @media (prefers-reduced-motion: reduce) {
    .flight,
    .done {
      --move: 0ms;
    }
  }

  @media (forced-colors: active) {
    .flown,
    .cuts,
    .halo,
    .end,
    .wait .end,
    .off .start,
    .off .end,
    .fail .end {
      stroke: CanvasText;
    }

    .start,
    .needs .end,
    .done .end {
      fill: CanvasText;
    }

    .end,
    .off .start {
      fill: Canvas;
    }
  }

  @media (max-width: 20rem) {
    .names span,
    .names span:first-child {
      flex-shrink: 1;
      white-space: normal;
    }

    .names span:last-child {
      text-align: end;
    }
  }
</style>
