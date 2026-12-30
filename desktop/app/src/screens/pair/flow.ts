// What the pages for adding tell each other and App.
import type { PairFailure, PairingStep } from '../../lib/api/types';

export type Page = 'what' | 'which' | 'show' | 'nums' | 'name' | 'way' | 'copy' | 'here' | 'paste';

/** Where the pages start: "Try again" goes back to where the person was. */
export interface Start {
  page: Page;
  /** Who is invited. */
  name?: string;
  /** An invitation already made, to be copied again. */
  link?: string;
}

/** The four pictures of one pairing: the answer goes with this id and no other. */
export interface Asked {
  id: string;
  name: string;
  emojis: Extract<PairingStep, { kind: 'emojis' }>['emojis'];
  person: boolean;
  /** The code shown here was made by this side, or was typed or pasted here. */
  inviter: boolean;
  /** The other side read the drawing, so it has already said yes. */
  theyScanned: boolean;
  from?: Start;
  /** Came in by "I have been invited": a device of one's own is told apart from a person. */
  invited?: boolean;
}

/** Why a pairing page ends; `stale` is a code left up too long, `offline` is seen here. */
export type Failure = PairFailure | 'offline' | 'tooMany' | 'stale';

export function asked(
  id: string,
  step: Extract<PairingStep, { kind: 'emojis' }>,
  inviter: boolean,
  theyScanned = false,
): Asked {
  const { peerName: name, emojis, person } = step;
  return { id, name, emojis, person, inviter, theyScanned };
}

/** Why `pairStart` was refused: the engine says `offline` when the server is out of reach. */
export const unstarted = (error: unknown): Failure =>
  (error as { code?: unknown } | null)?.code === 'offline' ? 'offline' : 'other';
