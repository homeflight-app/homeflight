// A drawing and nine digits on one page: two pairings, and the first to bring the pictures wins.
import { api } from '../../lib/api';
import type { AppEvent, PairingStep, PairStart } from '../../lib/api/types';
import { giveUp, held } from './doors';
import { asked, unstarted, type Asked, type Failure } from './flow';

/** Just before the ten minutes a code lives. */
export const RENEW_MS = 9.5 * 60 * 1000;
const RENEWALS = 2;
/** Doors opened again after a failure, drawing or numbers, per page. */
const REOPENINGS = 3;
/** How long after the server was out of reach, while the other door lives. */
const REOPEN_MS = 5000;

type Door = 'drawing' | 'numbers';
type Heard = Extract<AppEvent, { kind: 'pairing' }>;

export class TwoDoors {
  link = $state<string | null>(null);
  code = $state<string | null>(null);
  /** The numbers have failed too often: the drawing is alone. */
  alone = $state(false);
  /** The drawing has: the numbers are alone. */
  noDrawing = $state(false);

  #ids: Record<Door, string | null> = { drawing: null, numbers: null };
  #starting: Record<Door, boolean> = { drawing: false, numbers: false };
  /** Events that came before `pairStart` said whose they are. */
  #early: Heard[] = [];
  /** A renewal begins another round: what the one before asked for is given up. */
  #round = 0;
  #failures = 0;
  #renewals = 0;
  #done = false;
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(
    private readonly person: string | undefined,
    private readonly onasked: (asked: Asked) => void,
    private readonly onfail: (failure: Failure) => void,
  ) {}

  /** Starts, and returns what ends it all. */
  start(): () => void {
    if (!navigator.onLine) {
      this.onfail('offline');
      return () => {};
    }
    const stop = api.onEvent((event) => this.#hear(event));
    this.#open();
    this.#arm();
    return () => {
      stop();
      clearTimeout(this.#timer);
      // After the pictures the winner is App's question, not this page's.
      if (!this.#done) this.#shut();
      this.#done = true;
    };
  }

  #spec(door: Door): PairStart {
    if (this.person === undefined) {
      return { kind: door === 'drawing' ? 'inviteOwnQr' : 'inviteOwnCode' };
    }
    const by = door === 'drawing' ? 'qr' : 'code';
    return { kind: 'invitePerson', by, folder: null, nameHint: this.person };
  }

  #open(): void {
    if (!this.noDrawing) void this.#openDoor('drawing');
    if (!this.alone) void this.#openDoor('numbers');
  }

  async #openDoor(door: Door): Promise<void> {
    const round = this.#round;
    this.#starting[door] = true;
    let id: string;
    try {
      id = await api.pairStart(this.#spec(door));
    } catch (error) {
      if (round !== this.#round) return;
      this.#starting[door] = false;
      this.#dead(door, unstarted(error));
      return;
    }
    if (round !== this.#round || this.#done) return giveUp(api.pairCancel, id);
    this.#starting[door] = false;
    this.#ids[door] = id;
    held.add(id);
    for (const event of this.#early.filter((e) => e.id === id)) this.#hear(event);
  }

  #hear(event: AppEvent): void {
    if (event.kind !== 'pairing' || this.#done) return;
    const door = (['drawing', 'numbers'] as const).find((d) => this.#ids[d] === event.id);
    if (door) this.#step(door, event.id, event.step);
    else if (this.#starting.drawing || this.#starting.numbers) this.#early.push(event);
  }

  #step(door: Door, id: string, step: PairingStep): void {
    if (step.kind === 'showLink') this.link = step.link;
    else if (step.kind === 'showCode') this.code = step.code;
    else if (step.kind === 'emojis') {
      this.#done = true;
      clearTimeout(this.#timer);
      const other = this.#ids[door === 'drawing' ? 'numbers' : 'drawing'];
      if (other) giveUp(api.pairCancel, other);
      const peerName = this.person ?? step.peerName;
      this.onasked(asked(id, { ...step, peerName }, true, door === 'drawing'));
    } else if (step.kind === 'failed') {
      held.delete(id);
      this.#ids[door] = null;
      this.#dead(door, step.reason);
    }
  }

  /** One door failing leaves the page alone while the other lives. It is opened again by itself. */
  #dead(door: Door, reason: Failure): void {
    if (door === 'drawing') this.link = null;
    else this.code = null;
    this.#failures += 1;
    const spent = this.#failures > REOPENINGS;
    if (door === 'drawing') this.noDrawing = spent;
    else this.alone = spent;
    // Without the server, opening it again at once would only fail again.
    const offline = reason === 'offline' || !navigator.onLine;
    if (!spent && !offline) void this.#openDoor(door);
    const living = (d: Door) => this.#ids[d] !== null || this.#starting[d];
    if (living('drawing') || living('numbers')) {
      const round = this.#round;
      const later = () => {
        if (round === this.#round && !this.#done) void this.#openDoor(door);
      };
      if (!spent && offline) setTimeout(later, REOPEN_MS);
      return;
    }
    this.#done = true;
    clearTimeout(this.#timer);
    this.onfail(navigator.onLine ? reason : 'offline');
  }

  #shut(): void {
    this.#round += 1;
    for (const door of ['drawing', 'numbers'] as const) {
      const id = this.#ids[door];
      if (id) giveUp(api.pairCancel, id);
      this.#ids[door] = null;
      this.#starting[door] = false;
    }
    this.#early = [];
    this.link = this.code = null;
  }

  #arm(): void {
    this.#timer = setTimeout(() => {
      this.#shut();
      if (this.#renewals === RENEWALS) {
        this.#done = true;
        this.onfail('stale');
        return;
      }
      this.#renewals += 1;
      this.#open();
      this.#arm();
    }, RENEW_MS);
  }
}
