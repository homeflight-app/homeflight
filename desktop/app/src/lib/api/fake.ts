// An in-memory engine for tests and for the browser preview (no Tauri).
import { fakeFirst } from './fakeFirst';
import { fakeInvitations, invitePerson } from './fakeInvitations';
import { fakeMenu } from './fakeMenu';
import { pathInfo } from './fakePaths';
import { now, phrase, statePhrase, type FakeState } from './fakePhrases';
import type { Api } from './index';
import type {
  AppEvent,
  Destination,
  DeviceInfo,
  Diagnostics,
  Folder,
  NoteInput,
  NoteView,
  PairingStep,
  PairStart,
  Settings,
  Transfer,
} from './types';

const IDENTITY = '0123456789abcdef';
const PHONE_ID = 'fedcba9876543210';
const FOLDER_ID = '0011223344556677';
const NEW_DEVICE_ID = 'aaaabbbbccccdddd';
const NEW_DEVICE_NAME = 'Kitchen PC';
const CODE = '123456789';
const EMOJIS: [string, string, string, string] = ['🦊', '🌙', '🌵', '🎈'];
const PAIR_STEP_MS = 300;
const SEND_MS = 1000;
const SEND_TICK_MS = 90;

export type FakeApi = Api & {
  offline(id: string): void;
  /** "Settings…" of the macOS menu bar. */
  openSettings(): void;
  /** The other person opens the invitation `id`. */
  opened(id: string): void;
  receive(names: string[]): Transfer;
  failNext(): void;
  sendToApp(paths: string[]): void;
  askToQuit(): void;
  openedFolder: string | null;
} & Pick<ReturnType<typeof fakeFirst>, 'firstSend' | 'endedBy'>;

let deviceInfo: DeviceInfo = {
  name: 'Living room PC',
  identity: IDENTITY,
  platform: 1,
  relayUrl: 'https://relay.homeflight.app',
};

let settings: Settings = {
  keepHistory: true,
  guardian: true,
  openLinks: false,
  copyTexts: false,
  openFiles: false,
};

let folders: Folder[] = [{ id: FOLDER_ID, label: 'Photos', path: '/home/me/Pictures/Photos' }];

let destinations: Destination[] = [
  {
    id: `${IDENTITY}/${FOLDER_ID}`,
    kind: 'ownFolder',
    name: 'Living room PC',
    folder: 'Photos',
    platform: 1,
    lastUsed: 2000,
  },
  {
    id: PHONE_ID,
    kind: 'ownDevice',
    name: 'My phone',
    folder: null,
    platform: 6,
    lastUsed: 1000,
  },
];

const transfers: Transfer[] = [];
const listeners = new Set<(event: AppEvent) => void>();
const offlineIds = new Set<string>();
const timers = new Map<string, ReturnType<typeof setTimeout>[]>();
let failing = false;
let startsWithComputer = true;
const pendingFiles: string[] = [];
const fileListeners = new Set<() => void>();
const quitListeners = new Set<() => void>();
let transferSeq = 0;
let folderSeq = 0;
let pairingSeq = 0;
// The pairings whose other side has not answered yet.
const pairings = new Map<string, ReturnType<typeof setTimeout>>();

function settle(id: string): void {
  clearTimeout(pairings.get(id));
  pairings.delete(id);
}

function emit(event: AppEvent): void {
  for (const listener of [...listeners]) listener(event);
}

function later(id: string, ms: number, fire: () => void): void {
  const timer = setTimeout(fire, ms);
  const list = timers.get(id) ?? [];
  list.push(timer);
  timers.set(id, list);
}

function stopTimers(id: string): void {
  for (const timer of timers.get(id) ?? []) clearTimeout(timer);
  timers.delete(id);
}

function push(transfer: Transfer, state: FakeState): void {
  transfer.state = state;
  transfer.phrase = statePhrase(state, transfer.peerName, transfer.names.length);
  transfer.updated = now();
  emit({ kind: 'transfer', transfer: { ...transfer } });
}

function addSend(to: string, names: string[], bytes: number, note: NoteView | null): string {
  const dest = destinations.find((d) => d.id === to);
  if (!dest) throw new Error(`fake: unknown destination ${to}`);
  const transfer: Transfer = {
    id: `t${++transferSeq}`,
    direction: 'sent',
    peer: to,
    peerName: dest.name,
    names,
    bytes,
    state: { kind: 'preparing' },
    phrase: statePhrase({ kind: 'preparing' }, dest.name, names.length),
    updated: now(),
    folder: null,
    path: null,
    note,
    action: null,
  };
  transfers.unshift(transfer);
  push(transfer, { kind: 'preparing' });
  if (failing) {
    failing = false;
    later(transfer.id, SEND_MS, () =>
      push(transfer, { kind: 'failed', reason: 'other', time: now() }),
    );
    return transfer.id;
  }
  if (offlineIds.has(to)) {
    push(transfer, { kind: 'waiting', reason: { kind: 'deviceOn' } });
    return transfer.id;
  }
  for (let i = 0; i <= 10; i += 1) {
    later(transfer.id, i * SEND_TICK_MS, () =>
      push(transfer, { kind: 'sending', percent: i * 10 }),
    );
  }
  later(transfer.id, SEND_MS, () => {
    stopTimers(transfer.id);
    push(transfer, { kind: 'delivered', time: now() });
  });
  return transfer.id;
}

function baseName(path: string): string {
  return path.slice(path.lastIndexOf('/') + 1);
}

function noteView(note: NoteInput): NoteView {
  if (note.kind === 'text') return { linkHost: null, text: note.text };
  const match = /^https?:\/\/([^/]+)/.exec(note.url);
  return { linkHost: match ? match[1] : null, text: null };
}

/** A flat tile: enough to tell a picture from a glyph. */
function fakePicture(index: number): string {
  const colour = ['#f08a6c', '#5c9a62', '#7f6fc0', '#b3586b', '#3f8fb5'][index % 5];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="88" height="88"><rect width="88" height="88" fill="${colour}"/></svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

function receive(names: string[]): Transfer {
  const time = now();
  const transfer: Transfer = {
    id: `t${++transferSeq}`,
    direction: 'received',
    peer: PHONE_ID,
    peerName: 'My phone',
    names,
    bytes: names.length * 1024 * 1024,
    state: { kind: 'delivered', time },
    phrase: phrase('state.delivered', [['time', String(time)]]),
    updated: time,
    folder: 'Photos',
    path: '/home/me/Pictures/Photos',
    note: null,
    action: null,
  };
  transfers.unshift(transfer);
  emit({ kind: 'transfer', transfer: { ...transfer } });
  return { ...transfer };
}

function askPictures(id: string, person: boolean): void {
  const step: PairingStep = {
    kind: 'emojis',
    emojis: EMOJIS,
    peerName: fakeInvitations.name(id) ?? NEW_DEVICE_NAME,
    platform: 1,
    person,
  };
  emit({ kind: 'pairing', id, step });
}

export const fake: FakeApi = {
  ...fakeFirst({
    transfers,
    destinations: () => destinations,
    setDestinations: (list) => (destinations = list),
    emit,
  }),
  device: async () => ({ ...deviceInfo }),
  setName: async (name) => {
    deviceInfo = { ...deviceInfo, name };
    emit({ kind: 'device' });
  },
  setRelay: async (relay) => {
    deviceInfo = { ...deviceInfo, relayUrl: relay.url.length > 0 ? relay.url : null };
    emit({ kind: 'device' });
  },
  settings: async () => ({ ...settings }),
  setSettings: async (next) => {
    if (settings.keepHistory && !next.keepHistory) await fake.clearHistory();
    settings = { ...next };
  },
  diagnostics: async (): Promise<Diagnostics> => ({
    directBytes: 0,
    relayBytes: 0,
    relayConnected: deviceInfo.relayUrl !== null,
    version: '0.1.0',
  }),
  pairStart: async (start: PairStart) => {
    const id = `p${++pairingSeq}`;
    const link = 'https://homeflight.app/i#fake';
    if (start.kind === 'invitePerson') {
      invitePerson(id, start.nameHint, start.by === 'link');
    }
    const showLink =
      start.kind === 'inviteOwnQr' || (start.kind === 'invitePerson' && start.by !== 'code');
    const first: PairingStep = showLink
      ? { kind: 'showLink', link }
      : { kind: 'showCode', code: CODE };
    emit({ kind: 'pairing', id, step: first });
    const person = start.kind === 'invitePerson' || start.kind === 'joinPersonCode';
    // A link is opened days later, if ever: `opened` plays the other side.
    if (start.kind === 'invitePerson' && start.by === 'link') return id;
    pairings.set(
      id,
      setTimeout(() => {
        // Not one cancelled while a test held the clock.
        if (pairings.has(id)) askPictures(id, person);
      }, PAIR_STEP_MS),
    );
    return id;
  },
  pairConfirm: async (id, accepted) => {
    settle(id);
    if (!accepted) {
      emit({ kind: 'pairing', id, step: { kind: 'failed', reason: 'refused' } });
      return;
    }
    const invited = fakeInvitations.take(id);
    const name = invited ?? NEW_DEVICE_NAME;
    emit({ kind: 'pairing', id, step: { kind: 'paired', name } });
    destinations = [
      {
        id: NEW_DEVICE_ID,
        kind: invited === null ? 'ownDevice' : 'person',
        name,
        folder: null,
        platform: 1,
        lastUsed: now(),
      },
      ...destinations,
    ];
    emit({ kind: 'destinations' });
  },
  invitations: async () => fakeInvitations.list(),
  opened: (id) => askPictures(id, true),
  pairCancel: async (id) => {
    fakeInvitations.take(id);
    settle(id);
  },
  destinations: async () => [...destinations],
  renameDestination: async (id, name) => {
    destinations = destinations.map((d) => (d.id === id ? { ...d, name } : d));
    emit({ kind: 'destinations' });
  },
  removeDestination: async (id) => {
    destinations = destinations.filter((d) => d.id !== id);
    emit({ kind: 'destinations' });
  },
  folders: async () => [...folders],
  inspect: async (paths) => paths.map(pathInfo),
  addFolder: async (path, label) => {
    const id = `${FOLDER_ID.slice(0, 8)}${String(++folderSeq).padStart(8, '0')}`;
    const folder: Folder = { id, label, path };
    folders = [...folders, folder];
    return { ...folder };
  },
  removeFolder: async (id) => {
    folders = folders.filter((f) => f.id !== id);
    destinations = destinations.filter((d) => !d.id.endsWith(`/${id}`));
    emit({ kind: 'destinations' });
  },
  forecast: async (to) =>
    offlineIds.has(to)
      ? { blocked: false, phrases: [phrase('plan.off_sent_when_on')] }
      : { blocked: false, phrases: [phrase('plan.seconds')] },
  sendFiles: async (to, files) =>
    addSend(to, files.map(baseName), files.length * 1024 * 1024, null),
  sendNote: async (to, note) => {
    const value = note.kind === 'link' ? note.url : note.text;
    return addSend(to, [value], value.length, noteView(note));
  },
  transfers: async () => [...transfers],
  cancel: async (id) => {
    const transfer = transfers.find((t) => t.id === id);
    if (!transfer) return;
    stopTimers(id);
    push(transfer, { kind: 'cancelled', time: now() });
  },
  retry: async (id) => {
    const transfer = transfers.find((t) => t.id === id);
    if (!transfer) throw new Error(`fake: unknown transfer ${id}`);
    const again = addSend(transfer.peer, transfer.names, transfer.bytes, transfer.note);
    transfers.splice(transfers.indexOf(transfer), 1); // with no event, as the engine
    return again;
  },
  onEvent: (handler) => {
    listeners.add(handler);
    return () => {
      listeners.delete(handler);
    };
  },
  pickFiles: async () => ['/home/me/Pictures/beach.jpg', '/home/me/Pictures/sunset.jpg'],
  pickFolder: async () => '/home/me/Pictures',
  copiedFiles: async () => [],
  openedFolder: null,
  openFolder: async (id) => {
    fake.openedFolder = id;
  },
  openSent: async (id) => {
    fake.openedFolder = id;
  },
  picture: async (id, index) => {
    const name = transfers.find((t) => t.id === id)?.names[index];
    if (!name) throw new Error(`fake: no picture ${index} of ${id}`);
    return fakePicture(index);
  },
  openLink: async () => {},
  copyText: async () => {},
  ...fakeMenu,
  offline: (id) => {
    offlineIds.add(id);
  },
  receive,
  failNext: () => {
    failing = true;
  },
  autostart: async () => startsWithComputer,
  setAutostart: async (enabled) => {
    startsWithComputer = enabled;
  },
  startOver: async () => {},
  quit: async () => {},
  takePendingFiles: async () => pendingFiles.splice(0),
  onSendFiles: async (handler) => {
    fileListeners.add(handler);
    return () => {
      fileListeners.delete(handler);
    };
  },
  onQuitRequested: async (handler) => {
    quitListeners.add(handler);
    return () => {
      quitListeners.delete(handler);
    };
  },
  askToQuit: () => {
    for (const listener of [...quitListeners]) listener();
  },
  sendToApp: (paths) => {
    pendingFiles.push(...paths);
    for (const listener of [...fileListeners]) listener();
  },
};
