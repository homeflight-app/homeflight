import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { Api } from './index';
import type {
  AppEvent,
  Destination,
  DeviceInfo,
  Diagnostics,
  FirewallState,
  Folder,
  Forecast,
  Inbox,
  Invitation,
  NewDevice,
  PairNews,
  PathInfo,
  Settings,
  Transfer,
} from './types';

function onEvent(handler: (event: AppEvent) => void): () => void {
  let unlisten: (() => void) | undefined;
  let stopped = false;
  void listen<AppEvent>('hf', (event) => handler(event.payload)).then((stop) => {
    if (stopped) stop();
    else unlisten = stop;
  });
  return () => {
    stopped = true;
    if (unlisten) unlisten();
  };
}

export const tauri: Api = {
  setLanguage: (locale, chosen) => invoke('set_language', { locale, chosen }) as Promise<void>,
  setTheme: (theme) => invoke('set_theme', { theme }) as Promise<void>,
  inbox: () => invoke('inbox') as Promise<Inbox>,
  inboxRefused: () => invoke('inbox_refused') as Promise<boolean>,
  chooseInbox: (path) => invoke('choose_inbox', { path }) as Promise<Inbox>,
  firewallState: () => invoke('firewall_state') as Promise<FirewallState>,
  openFirewall: () => invoke('open_firewall') as Promise<void>,
  newDevice: () => invoke('new_device') as Promise<NewDevice | null>,
  notifyFailure: (title) => invoke('notify_failure', { title }) as Promise<void>,
  autostart: () => invoke('autostart') as Promise<boolean | null>,
  startOver: () => invoke('start_over') as Promise<void>,
  setAutostart: (enabled) => invoke('set_autostart', { enabled }) as Promise<void>,
  quit: () => invoke('quit') as Promise<void>,
  takePendingFiles: () => invoke('take_pending_files') as Promise<string[]>,
  onSendFiles: (handler) => listen('send-files', () => handler()),
  takePendingSettings: () => invoke('take_pending_settings') as Promise<boolean>,
  onOpenSettings: (handler) => listen('open-settings', () => handler()),
  takePendingQuit: () => invoke('take_pending_quit') as Promise<boolean>,
  onQuitAsked: (handler) => listen('quit-asked', () => handler()),
  onQuitRequested: (handler) => listen('quit-requested', () => handler()),
  openAgain: () => invoke('open_again') as Promise<void>,
  device: () => invoke('device') as Promise<DeviceInfo>,
  setName: (name) => invoke('set_name', { name }) as Promise<void>,
  setRelay: (relay) => invoke('set_relay', { relay }) as Promise<void>,
  settings: () => invoke('settings') as Promise<Settings>,
  setSettings: (settings) => invoke('set_settings', { settings }) as Promise<void>,
  diagnostics: () => invoke('diagnostics') as Promise<Diagnostics>,
  pairStart: (start) => invoke('pair_start', { start }) as Promise<string>,
  pairConfirm: (id, accepted) => invoke('pair_confirm', { id, accepted }) as Promise<void>,
  pairCancel: (id) => invoke('pair_cancel', { id }) as Promise<void>,
  pairNews: () => invoke('pair_news') as Promise<PairNews>,
  invitations: () => invoke('invitations') as Promise<Invitation[]>,
  destinations: () => invoke('destinations') as Promise<Destination[]>,
  renameDestination: (id, name) => invoke('rename_destination', { id, name }) as Promise<void>,
  removeDestination: (id) => invoke('remove_destination', { id }) as Promise<void>,
  folders: () => invoke('folders') as Promise<Folder[]>,
  inspect: (paths) => invoke('inspect_paths', { paths }) as Promise<PathInfo[]>,
  addFolder: (path, label) => invoke('add_folder', { path, label }) as Promise<Folder>,
  removeFolder: (id) => invoke('remove_folder', { id }) as Promise<void>,
  forecast: (to, bytes) => invoke('forecast', { to, bytes }) as Promise<Forecast>,
  sendFiles: (to, files) => invoke('send_files', { to, files }) as Promise<string>,
  sendNote: (to, note) => invoke('send_note', { to, note }) as Promise<string>,
  transfers: () => invoke('transfers') as Promise<Transfer[]>,
  clearHistory: () => invoke('clear_history') as Promise<void>,
  acceptFirst: (id, accept) => invoke('accept_first', { id, accept }) as Promise<void>,
  cancel: (id) => invoke('cancel', { id }) as Promise<void>,
  retry: (id) => invoke('retry', { id }) as Promise<string>,
  onEvent,
  pickFiles: () => invoke('pick_files') as Promise<string[]>,
  pickFolder: () => invoke('pick_folder') as Promise<string | null>,
  copiedFiles: () => invoke('copied_files') as Promise<string[]>,
  openFolder: (id) => invoke('open_folder', { id }) as Promise<void>,
  openSent: (id) => invoke('open_sent', { id }) as Promise<void>,
  picture: (id, index) => invoke('picture', { id, index }) as Promise<string>,
  openLink: (recordId) => invoke('open_link', { recordId }) as Promise<void>,
  openPage: (page) => invoke('open_page', { page }) as Promise<void>,
  copyText: (recordId) => invoke('copy_text', { recordId }) as Promise<void>,
};
