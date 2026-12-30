import { api } from './api';
import type {
  AppEvent,
  Destination,
  DeviceInfo,
  Inbox,
  Invitation,
  NewDevice,
  Transfer,
} from './api/types';

interface Stores {
  device: DeviceInfo | null;
  destinations: Destination[];
  transfers: Transfer[];
  invitations: Invitation[];
  /** The last device of mine that joined by itself, for Home to say so that day. */
  newDevice: NewDevice | null;
  /** Where what arrives is saved; null when the shell does not say. */
  inbox: Inbox | null;
  /** The system does not let the app save what arrives. */
  refused: boolean;
}

export const stores = $state<Stores>({
  device: null,
  destinations: [],
  transfers: [],
  invitations: [],
  newDevice: null,
  inbox: null,
  refused: false,
});

/** The engine sends no event of its own for invitations: ask after anything that changes them. */
export async function loadInvitations(): Promise<void> {
  stores.invitations = await api.invitations();
}

let loading: Promise<void> | null = null;
let listening = false;
/** Transfers told while the list was being read: newer than what the list says. */
let early: Record<string, Transfer> | null = null;

export function load(): Promise<void> {
  // One that failed is not kept: the next call reads again.
  loading ??= begin().catch((error: unknown) => {
    loading = null;
    throw error;
  });
  return loading;
}

async function begin(): Promise<void> {
  if (!listening) api.onEvent(apply);
  listening = true;
  const told: Record<string, Transfer> = (early = {});
  const [device, destinations, transfers, newDevice, inbox, refused] = await Promise.all([
    api.device(),
    api.destinations(),
    api.transfers(),
    api.newDevice?.(),
    api.inbox?.(),
    api.inboxRefused?.(),
  ]);
  stores.device = device;
  stores.destinations = destinations;
  stores.transfers = transfers.map((t) => told[t.id] ?? t);
  for (const t of Object.values(told)) {
    if (!transfers.some((read) => read.id === t.id)) stores.transfers.unshift(t);
  }
  early = null;
  stores.inbox = inbox ?? null;
  stores.refused = refused ?? false;
  stores.newDevice ??= newDevice ?? null;
  void loadInvitations();
}

/** A row says the name its peer has now. Only names are taken: an event may have told a newer state. */
function rename(now: Transfer[]): void {
  const names = new Map(now.map((t) => [t.id, t.peerName]));
  for (const row of stores.transfers) {
    const name = names.get(row.id);
    if (name === undefined || name === row.peerName) continue;
    row.phrase = {
      ...row.phrase,
      params: row.phrase.params.map(([key, value]) => [key, key === 'name' ? name : value]),
    };
    row.peerName = name;
  }
}

const retrying: Record<string, Promise<void> | undefined> = {};

/** Sends a failed one again. The engine takes the old one out of its list and says nothing of it. */
export function retry(id: string): Promise<void> {
  // A second press while the first is on its way would send twice.
  return (retrying[id] ??= api
    .retry(id)
    .then(() => {
      stores.transfers = stores.transfers.filter((t) => t.id !== id);
    })
    .finally(() => delete retrying[id]));
}

/** Takes out the rows that left the engine's list; one told while it was read stays. */
async function forget(): Promise<void> {
  const shown = stores.transfers.map((t) => t.id);
  const left = (await api.transfers()).map((t) => t.id);
  const gone = shown.filter((id) => !left.includes(id));
  stores.transfers = stores.transfers.filter((t) => !gone.includes(t.id));
}

function apply(event: AppEvent): void {
  if (event.kind === 'device') {
    void api.device().then((device) => (stores.device = device));
  } else if (event.kind === 'inbox') {
    void api.inbox?.().then((inbox) => (stores.inbox = inbox));
    void api.inboxRefused?.().then((refused) => (stores.refused = refused));
  } else if (event.kind === 'newDevice') {
    stores.newDevice = event.device;
  } else if (event.kind === 'pairing') {
    void loadInvitations();
  } else if (event.kind === 'destinations') {
    void loadInvitations();
    void api.destinations().then((destinations) => (stores.destinations = destinations));
    void api.transfers().then(rename);
  } else if (event.kind === 'history') {
    void forget();
  } else if (event.kind === 'transfer') {
    if (early) early[event.transfer.id] = event.transfer;
    const index = stores.transfers.findIndex((t) => t.id === event.transfer.id);
    if (index === -1) stores.transfers.unshift(event.transfer);
    else stores.transfers[index] = event.transfer;
  }
}
