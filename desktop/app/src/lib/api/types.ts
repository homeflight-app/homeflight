// TypeScript mirrors of the types of `hf-core`'s interface (`crates/hf-core/src/api`), in camelCase.
// Enums are tagged with `kind`, as the screens expect.

export interface DeviceInfo {
  name: string;
  identity: string;
  platform: number;
  relayUrl: string | null;
}

export interface RelayConfig {
  url: string;
  dev: boolean;
  pinCert: number[] | null;
  irohRelay: string | null;
  irohPinCert: number[] | null;
}

export interface Settings {
  keepHistory: boolean;
  guardian: boolean;
  openLinks: boolean;
  copyTexts: boolean;
  openFiles: boolean;
}

export interface Diagnostics {
  directBytes: number;
  relayBytes: number;
  /** Null while the engine waits for the first device, and calls nobody. */
  relayConnected: boolean | null;
  version: string;
}

export type InviteBy = 'qr' | 'link' | 'code';

export type PairStart =
  | { kind: 'inviteOwnQr' }
  | { kind: 'inviteOwnCode' }
  | { kind: 'joinLink'; link: string; scanned: boolean }
  | { kind: 'joinCode'; code: string }
  /** Numbers given by another person; `joinCode` is always an own device. */
  | { kind: 'joinPersonCode'; code: string }
  /** `folder`: the id of the folder where what they send goes; null: their own in Downloads. */
  | { kind: 'invitePerson'; by: InviteBy; folder: string | null; nameHint: string };

/** An invitation still open; `pairCancel(id)` burns it. */
export interface Invitation {
  id: string;
  nameHint: string;
  link: string;
  expires: number;
}

/** What a page that has just come up is told of the pairings. */
export interface PairNews {
  /** Answered "Yes", with their end not said yet. */
  answered: string[];
  /** The questions that wait, and the ends no window has said; `inviter`, whether this side invited. */
  steps: { id: string; step: PairingStep; inviter: boolean }[];
  /** Ran out while the app was running; without link or time. */
  expired: Invitation[];
}

export type PairFailure =
  'used' | 'expired' | 'refused' | 'timeout' | 'notFromCamera' | 'already' | 'other';

export type PairingStep =
  | { kind: 'showLink'; link: string }
  | { kind: 'showCode'; code: string }
  | {
      kind: 'emojis';
      emojis: [string, string, string, string];
      peerName: string;
      platform: number;
      person: boolean;
    }
  | { kind: 'paired'; name: string }
  | { kind: 'failed'; reason: PairFailure };

export type DestinationKind = 'ownFolder' | 'ownDevice' | 'person';

export interface Destination {
  id: string;
  kind: DestinationKind;
  name: string;
  folder: string | null;
  platform: number;
  lastUsed: number;
  /** The other side ended the relation: nothing can be sent there. */
  ended?: boolean;
}

export interface Folder {
  id: string;
  label: string;
  path: string;
}

export interface PathInfo {
  path: string;
  bytes: number;
  isDir: boolean;
  readable: boolean;
}

export interface Phrase {
  key: string;
  params: [string, string][];
}

export interface Forecast {
  blocked: boolean;
  phrases: Phrase[];
}

export type NoteInput = { kind: 'link'; url: string } | { kind: 'text'; text: string };

export type Direction = 'sent' | 'received';

export type WaitReason =
  | { kind: 'tap' }
  | { kind: 'deviceOn' }
  | { kind: 'accept' }
  | { kind: 'opensApp' }
  | { kind: 'quotaToday'; reset: number }
  | { kind: 'confirmation' };

export type FailReason = 'damaged' | 'noSpace' | 'other';

export type SendState =
  | { kind: 'preparing' }
  | { kind: 'sending'; percent: number }
  | { kind: 'heldBy'; guardian: string }
  | { kind: 'waiting'; reason: WaitReason }
  | { kind: 'needsYou' }
  | { kind: 'retrying' }
  | { kind: 'delivered'; time: number }
  | { kind: 'declined'; time: number }
  | { kind: 'failed'; reason: FailReason; time: number }
  | { kind: 'expired'; time: number }
  | { kind: 'cancelled'; time: number };

export type ReceivedAct = 'openLink' | 'copy' | 'copyCode' | 'openFile';

export type ReceivedAction =
  { kind: 'auto'; act: ReceivedAct } | { kind: 'button'; act: ReceivedAct } | { kind: 'show' };

export interface NoteView {
  linkHost: string | null;
  text: string | null;
}

export interface Transfer {
  id: string;
  direction: Direction;
  peer: string;
  peerName: string;
  names: string[];
  bytes: number;
  state: SendState;
  phrase: Phrase;
  updated: number;
  folder: string | null;
  path: string | null;
  note: NoteView | null;
  action: ReceivedAction | null;
  /** A send that failed or expired and can be made again. */
  canRetry?: boolean;
  /** A send that has not ended, or that failed for want of space and goes on once there is some. */
  canCancel?: boolean;
}

/** A path (`FileSource::Path`). */
export type FileSource = string;

/** A device of mine that joined by itself; `at` in Unix seconds. */
export interface NewDevice {
  name: string;
  at: number;
}

/** What Windows' firewall does with this program: `none`, it has not asked yet; `unknown` on any other system. */
export type FirewallState = 'unknown' | 'none' | 'allowed' | 'blocked';

/** Where what arrives is saved on this computer. */
export interface Inbox {
  /** The chosen folder while it can be used, also when the change still waits. */
  path: string;
  /** The usual folder, `Homeflight` in Downloads. */
  standard: string;
}

export type AppEvent =
  | { kind: 'device' }
  | { kind: 'destinations' }
  | { kind: 'pairing'; id: string; step: PairingStep }
  | { kind: 'transfer'; transfer: Transfer }
  | { kind: 'act'; id: string; action: ReceivedAction }
  /** Transfers left the list: ask again. */
  | { kind: 'history' }
  | { kind: 'firstSend'; id: string; from: string; count: number; bytes: number }
  // The two of the shell, not of the engine.
  | { kind: 'newDevice'; device: NewDevice }
  | { kind: 'inbox' }
  /** The user clicked a notice; `ask`, of a first send. */
  | { kind: 'noticeOpened'; ask: boolean };
