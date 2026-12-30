import { fake } from './fake';
import type { FakeApi } from './fake';
import { tauri } from './tauri';
import type {
  AppEvent,
  Destination,
  DeviceInfo,
  Diagnostics,
  FileSource,
  FirewallState,
  Folder,
  Forecast,
  Inbox,
  Invitation,
  NewDevice,
  NoteInput,
  PathInfo,
  PairNews,
  PairStart,
  RelayConfig,
  Settings,
  Transfer,
} from './types';

export interface Api {
  device(): Promise<DeviceInfo>;
  /** Opens an engine that could not be, as once its keyring is unlocked; rejects with why it still is not. */
  openAgain?(): Promise<void>;
  setName(name: string): Promise<void>;
  setRelay(relay: RelayConfig): Promise<void>;
  settings(): Promise<Settings>;
  setSettings(settings: Settings): Promise<void>;
  diagnostics(): Promise<Diagnostics>;
  pairStart(start: PairStart): Promise<string>;
  pairConfirm(id: string, accepted: boolean): Promise<void>;
  pairCancel(id: string): Promise<void>;
  invitations(): Promise<Invitation[]>;
  /** What happened with no window; each end is given once. */
  pairNews?(): Promise<PairNews>;
  destinations(): Promise<Destination[]>;
  renameDestination(id: string, name: string): Promise<void>;
  removeDestination(id: string): Promise<void>;
  folders(): Promise<Folder[]>;
  inspect(paths: string[]): Promise<PathInfo[]>;
  addFolder(path: string, label: string): Promise<Folder>;
  removeFolder(id: string): Promise<void>;
  forecast(to: string, bytes: number): Promise<Forecast>;
  sendFiles(to: string, files: FileSource[]): Promise<string>;
  sendNote(to: string, note: NoteInput): Promise<string>;
  transfers(): Promise<Transfer[]>;
  /** Forgets what ended, and no file; the event `history` says to read the list again. */
  clearHistory(): Promise<void>;
  /** The answer to a person's first send. */
  acceptFirst(id: string, accept: boolean): Promise<void>;
  cancel(id: string): Promise<void>;
  retry(id: string): Promise<string>;
  onEvent(handler: (event: AppEvent) => void): () => void;
  pickFiles(): Promise<string[]>;
  pickFolder(): Promise<string | null>;
  /** The files copied in the file manager: the page is not told where they are. */
  copiedFiles(): Promise<string[]>;
  openFolder(id: string): Promise<void>;
  /** The folder of a sent file; rejects with `{ code: 'gone' }` when it is not there. */
  openSent(id: string): Promise<void>;
  /** The received picture `index` as a `data:` URL; rejects when there is none to draw. */
  picture(id: string, index: number): Promise<string>;
  openLink(recordId: string): Promise<void>;
  copyText(recordId: string): Promise<void>;
  /** A page of the website, in the browser and in the user's language. */
  openPage(page: 'privacy' | 'terms'): Promise<void>;
  inbox?(): Promise<Inbox>;
  /** Whether the system does not let the app save what arrives; the event `inbox` says when it changes. */
  inboxRefused?(): Promise<boolean>;
  /** Without a path, the usual folder; rejects for one that cannot be. The change waits until nothing is
   * half received or being sent: the event `inbox` says when it is done. */
  chooseInbox?(path: string | null): Promise<Inbox>;
  firewallState?(): Promise<FirewallState>;
  /** Opens Windows' own page of the programs its firewall allows. */
  openFirewall?(): Promise<void>;
  /** The last device of mine that joined by itself. */
  newDevice?(): Promise<NewDevice | null>;
  /** Says in a notice what a hidden window cannot show. */
  notifyFailure?(title: string): Promise<void>;
  setLanguage?(locale: string, chosen: boolean): Promise<void>;
  setTheme?(theme: string): Promise<void>;
  /** Null when it cannot be changed from here (the Store package). */
  autostart(): Promise<boolean | null>;
  setAutostart(enabled: boolean): Promise<void>;
  /** Puts aside the state whose key is lost and makes a new one: everything is added again. */
  startOver(): Promise<void>;
  quit(): Promise<void>;
  /** The files `homeflight send` left for the Send screen; each is given once. */
  takePendingFiles(): Promise<string[]>;
  /** Says that there are new pending files; resolves once it is listening. */
  onSendFiles(handler: () => void): Promise<() => void>;
  /** Whether the macOS menu bar asked for Settings; each order is given once. */
  takePendingSettings(): Promise<boolean>;
  /** Says that there is such an order; resolves once it is listening. */
  onOpenSettings(handler: () => void): Promise<() => void>;
  /** Whether the tray or the menu asked to quit; each order is given once. */
  takePendingQuit?(): Promise<boolean>;
  /** Says that there is such an order, to be asked about here; resolves once it is listening. */
  onQuitAsked?(handler: () => void): Promise<() => void>;
  /** Says that the system ends the app: nothing is asked. */
  onQuitRequested(handler: () => void): Promise<() => void>;
}

export const api: Api =
  typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window ? tauri : fake;

declare global {
  interface Window {
    __fake?: FakeApi;
  }
}

if (typeof window !== 'undefined' && api === fake) window.__fake = fake;
