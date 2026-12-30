// The try of a relay: it goes on, and its end is told, whatever page is open.
import { api } from './api';

export const HOMEFLIGHT = new URL('https://relay.homeflight.app');
/** Where the address of one's own relay stays for the next time. */
const KEPT = 'hf.relay';

/** A word alone, which is a slip and no relay's name: who has one with such a name writes its port or "https://". */
export const WORD = /^(?!localhost\.?(\/|$))[^.:/]+\.?(\/|$)/i;
/** A `host` as it has to be typed. */
export const typable = (host: string) => (WORD.test(host) ? `https://${host}` : host);
export const kept = () => localStorage.getItem(KEPT);

export function parsed(url: string): URL | null {
  try {
    return new URL(url);
  } catch {
    return null;
  }
}

/** With another port it is another relay. */
export const isHomeflight = ({ hostname, port }: URL): boolean =>
  hostname === HOMEFLIGHT.hostname && port === HOMEFLIGHT.port;

export const relay = $state({
  /** The host, and port, of the relay in use, when it is not Homeflight's. */
  own: null as string | null,
  /** One's own that was tried last and is not in use. */
  tried: null as string | null,
  /** The key of what is said of the choice. */
  said: '',
});

/** What is told on any page: a try under way, or one that failed. */
export const failed = () => ['relay.silent', 'relay.silent_first'].includes(relay.said);
export const trying = () => relay.said === 'relay.trying';

export async function readRelay(): Promise<void> {
  const url = parsed((await api.device()).relayUrl ?? '');
  relay.own = url && !isHomeflight(url) ? url.host : null;
  if (relay.own) localStorage.setItem(KEPT, typable(relay.own));
}

let end: Promise<void> = Promise.resolve();

/** Tries `url`. One that does not answer changes nothing: the engine keeps the one before. */
export function tryRelay(url: URL, first: boolean): Promise<void> {
  relay.said = 'relay.trying';
  relay.tried = isHomeflight(url) ? null : url.host;
  if (relay.tried) localStorage.setItem(KEPT, typable(relay.tried));
  const change = { url: url.origin, dev: false, pinCert: null, irohRelay: null, irohPinCert: null };
  end = api.setRelay(change).then(
    async () => {
      await readRelay();
      relay.tried = null;
      relay.said = 'relay.changed';
    },
    () => {
      relay.said = first && relay.own === null ? 'relay.silent_first' : 'relay.silent';
    },
  );
  return end;
}

/** Waits for the try under way; false when it ends in a failure, which is on screen from now on. */
export async function settled(): Promise<boolean> {
  if (!trying()) return true;
  await end;
  return !failed();
}

/** Settings goes, or comes: what was read there is not said again, but on the first page. */
export function leaveRelay(first: boolean): void {
  if (trying() || (first && failed())) return;
  relay.said = '';
  relay.tried = null;
}
