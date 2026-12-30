// What a transfer is called in the list and in notifications.
import { api } from '../../lib/api';
import type { SendState, Transfer } from '../../lib/api/types';
import { firstSends, waits } from '../../lib/firstSend.svelte';
import { currentLocale, phrase, t, tn } from '../../lib/i18n';
import { bytes, time } from '../../lib/i18n/format';
import { stores } from '../../lib/stores.svelte';
import kinds from '../../lib/kinds.json';

// The table the notices of Rust read too.
const ending = (of: string[]) => new RegExp(`\\.(${of.join('|')})$`, 'i');
const PHOTO = ending(kinds.photos);
const VIDEO = ending(kinds.videos);

export type Kind = 'photos' | 'videos' | 'media' | 'files';

/** What the names are: `media` is photos and videos together. */
export function kindOf(names: string[]): Kind {
  const all = (...of: RegExp[]) => names.every((name) => of.some((kind) => kind.test(name)));
  if (names.length === 0 || !all(PHOTO, VIDEO)) return 'files';
  return all(PHOTO) ? 'photos' : all(VIDEO) ? 'videos' : 'media';
}

/** The text of `key` followed by the kind of `names`, with their count; `media` are always several. */
export function counted(key: string, names: string[], params: Record<string, string> = {}): string {
  const kind = kindOf(names);
  if (kind === 'media') return t(key + kind, { ...params, count: String(names.length) });
  return tn(key + kind, names.length, params);
}

/** A send without space that goes on by itself once there is some: only its engine's sentence says so. */
export const goesOn = (x: Transfer) => x.state.kind === 'failed' && x.canCancel === true;

export function isFinal(state: SendState): boolean {
  return ['delivered', 'declined', 'failed', 'expired', 'cancelled'].includes(state.kind);
}

/** Ended for good: what clearing the history takes away. */
export const ended = (x: Transfer) => isFinal(x.state) && !goesOn(x);

/** The question of a person's first send. A waiting note says neither its kind nor a name. */
export function asks(transfer: Transfer, name = transfer.peerName): string {
  const { names } = transfer;
  if (names.length === 0) return t('first.ask_note', { name });
  return counted('first.ask_', names, { name, size: bytes(transfer.bytes) });
}

/** Something received that will never arrive: it has no row. */
export function nothingCame(transfer: Transfer): boolean {
  const kind = transfer.state?.kind;
  return (
    transfer.direction === 'received' &&
    (kind === 'declined' || kind === 'expired' || kind === 'cancelled')
  );
}

/** The name the user knows the other side by: theirs, when they changed it. */
export function peerOf(transfer: Transfer): string {
  return stores.destinations.find((d) => d.id === transfer.peer)?.name ?? transfer.peerName;
}

/** The engine's sentence for a state, with that name. */
export function said(transfer: Transfer): string {
  const { phrase: told } = transfer;
  const params = told.params.map(([key, value]): [string, string] => [
    key,
    key === 'name' ? peerOf(transfer) : value,
  ]);
  // No percentage is written: the line shows it.
  if (told.key === 'state.sending') return t('phone.sending_to', { name: peerOf(transfer) });
  return phrase({ ...told, params });
}

export function title(transfer: Transfer): string {
  const { note, names } = transfer;
  const name = peerOf(transfer);
  const sent = transfer.direction === 'sent';
  if (!note && names.length === 0) return t('first.from_note', { name });
  if (note) {
    const kind = note.text === null ? 'link' : 'text';
    return t(`row.${sent ? 'sent' : 'got'}_${kind}`, { name });
  }
  if (kindOf(names) !== 'files') return counted(sent ? 'row.sent_' : 'received.', names, { name });
  if (names.length === 1) {
    return t(sent ? 'row.sent_named' : 'row.got_named', { file: names[0], name });
  }
  return tn(sent ? 'row.sent_files' : 'received.title', names.length, { name });
}

/** Received or sent, for what did arrive; of the rest its own state says enough. */
export function word({ state, direction }: Transfer): string | undefined {
  return state.kind === 'delivered' ? t(`row.${direction}`) : undefined;
}

export function sub(transfer: Transfer): string {
  const { state, note, folder, path } = transfer;
  if (transfer.direction === 'sent') {
    // The row says the time, but for a refused one: the engine's sentences would say it twice.
    if (state.kind === 'declined') return t('state.declined', { time: time(state.time) });
    if (state.kind === 'delivered' || state.kind === 'cancelled') return t(`row.${state.kind}`);
    return ended(transfer) ? t('chip.failed') : said(transfer);
  }
  if (waits(transfer)) {
    return t(firstSends.answered.includes(transfer.id) ? 'first.coming' : 'first.waiting');
  }
  if (note) return note.linkHost ?? (note.text ?? '').slice(0, 80);
  if (folder) return t('row.in', { folder });
  return landed(path);
}

const steps = (path: string) => path.split(/[\\/]/).filter((step) => step !== '');

/** The name of a folder; a root is its whole path. */
export const folderName = (path: string) => steps(path).at(-1) ?? path;

/** Where `path` is: in the usual folder what a person sends lands in their own directory, named at
 * pairing; of any other its name is enough. The notices of Rust say the same (`inbox.rs`). */
function landed(path: string | null): string {
  const usual = t('row.in_downloads');
  const at = steps(path ?? stores.inbox?.path ?? '');
  const standard = steps(stores.inbox?.standard ?? '').join('/');
  const is = (dir: string[]) =>
    standard ? dir.join('/') === standard : dir.at(-1) === 'Homeflight';
  if (is(at.slice(0, -1))) return `${usual} › ${at.at(-1)}`;
  return at.length === 0 || is(at) || !standard ? usual : at.at(-1)!;
}

export function glyph(transfer: Transfer): 'image' | 'video' | 'doc' | 'link' | 'text' {
  if (transfer.note) return transfer.note.text === null ? 'link' : 'text';
  const kind = kindOf(transfer.names);
  if (kind === 'videos') return 'video';
  return kind === 'files' ? 'doc' : 'image';
}

export interface Day {
  label: string;
  items: Transfer[];
}

/** The transfers by the day of their last change, newest first; `now` in seconds. */
export function days(transfers: Transfer[], now: number): Day[] {
  const today = new Date(now * 1000);
  const yesterday = new Date(today);
  yesterday.setDate(today.getDate() - 1);
  const dayFormat = (year?: 'numeric') =>
    new Intl.DateTimeFormat(currentLocale(), {
      weekday: 'long',
      day: 'numeric',
      month: 'long',
      year,
    });
  const [thisYear, otherYear] = [dayFormat(), dayFormat('numeric')];
  const long = (date: Date) => {
    const format = date.getFullYear() === today.getFullYear() ? thisYear : otherYear;
    const text = format.format(date);
    return text.charAt(0).toLocaleUpperCase(currentLocale()) + text.slice(1);
  };
  const result: Day[] = [];
  for (const item of [...transfers].sort((a, b) => b.updated - a.updated)) {
    const date = new Date(item.updated * 1000);
    const day = date.toDateString();
    const label =
      day === today.toDateString()
        ? t('home.today')
        : day === yesterday.toDateString()
          ? t('home.yesterday')
          : long(date);
    const last = result.at(-1);
    if (last?.label === label) last.items.push(item);
    else result.push({ label, items: [item] });
  }
  return result;
}

const DRAWN = /\.(jpe?g|png|gif|webp)$/i;
const SIDE = 88;
const drawn = new Map<string, Promise<string | null>>();

/** A small copy of a whole photo, so that the list does not keep the large one. */
async function shrunk(url: string): Promise<string> {
  const image = new Image();
  image.src = url;
  await image.decode();
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = SIDE;
  const side = Math.min(image.naturalWidth, image.naturalHeight);
  const x = (image.naturalWidth - side) / 2;
  const y = (image.naturalHeight - side) / 2;
  canvas.getContext('2d')?.drawImage(image, x, y, side, side, 0, 0, SIDE, SIDE);
  return canvas.toDataURL('image/jpeg', 0.85);
}

/** Up to five pictures of something received and saved; each is null when it cannot be drawn. */
export function pictures(transfer: Transfer): Promise<string | null>[] {
  const { id, direction, state, names } = transfer;
  if (direction !== 'received' || state.kind !== 'delivered') return [];
  const found = names.flatMap((name, index) => (DRAWN.test(name) ? [index] : []));
  return found.slice(0, 5).map((index) => {
    const key = `${id}/${index}`;
    let one = drawn.get(key);
    if (!one) {
      // A webview that cannot shrink it shows it as it is.
      one = api.picture(id, index).then(
        (url) => shrunk(url).catch(() => url),
        () => null,
      );
      drawn.set(key, one);
    }
    return one;
  });
}
