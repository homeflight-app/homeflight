// The flight line. It is drawn as wide as its place, in px: the
// ends stay 16 from the sides, and the line gets taller as it gets longer (320 x 62 at least).
import type { SendState } from '../api/types';

/** `needs`: the other one is there and the next step is the user's. `off`: this one has no network. */
export type FlightKind = 'go' | 'wait' | 'needs' | 'off' | 'fail' | 'done';

/** The height of both ends for a line `width` px wide; the drawing is 12 taller. */
export function baseline(width: number): number {
  return Math.min(72, 50 + Math.max(0, width - 353) * 0.04);
}

export function arc(width = 320): string {
  const base = baseline(width);
  return `M16 ${base}Q${width / 2} -6 ${width - 16} ${base}`;
}

export function point(t: number, width = 320): { x: number; y: number } {
  const u = 1 - t;
  const base = baseline(width);
  return {
    x: 16 * u * u + width * t * u + (width - 16) * t * t,
    y: base * u * u - 12 * t * u + base * t * t,
  };
}

/** The slope of the arc at `t`, in degrees. */
export function angle(t: number, width = 320): number {
  return (Math.atan2(2 * (baseline(width) + 6) * (2 * t - 1), width - 32) * 180) / Math.PI;
}

export function kind(state: SendState): FlightKind {
  switch (state.kind) {
    case 'preparing':
    case 'sending':
    case 'retrying':
      return 'go';
    case 'heldBy':
    case 'waiting':
      return 'wait';
    case 'needsYou':
      return 'needs';
    case 'delivered':
      return 'done';
    case 'failed':
    case 'expired':
    case 'declined':
    case 'cancelled':
      return 'fail';
  }
}

/** Where the bird of a state alone is, 0 to 1. */
export function progress(state: SendState): number {
  if (state.kind === 'sending') return 0.06 + (0.88 * state.percent) / 100;
  switch (kind(state)) {
    case 'go':
      return 0.06;
    case 'wait':
    case 'needs':
      return 0.3;
    case 'off':
      return 0.17;
    case 'fail':
      return 0.52;
    case 'done':
      return 1;
  }
}

/**
 * Where the bird is once it has been at `last`: within one flight it never goes back, whatever it waits
 * for or sends again. Only a failure has its own place.
 */
export function onwards(state: SendState, last: number, offline = false): number {
  const now = kind(state);
  if (now === 'fail') return progress(state);
  return Math.max(last, offline && now !== 'done' ? 0.17 : progress(state));
}
