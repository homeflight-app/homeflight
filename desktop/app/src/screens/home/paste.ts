// What a paste holds.
import type { NoteInput } from '../../lib/api/types';

/** Whether the key that is down is held, which repeats the paste. */
let repeated = false;
addEventListener('keydown', (event) => (repeated = event.repeat), true);
addEventListener('keyup', () => (repeated = false), true);
export const held = () => repeated;

/** The paths of files copied in a file manager, when the page is told them. An address written as text is text. */
export function copied(data: DataTransfer): string[] {
  const list = data.getData('text/uri-list');
  const lines = list.split(/\r?\n/).filter((line) => line && !line.startsWith('#'));
  if (!lines.every((line) => line.startsWith('file://'))) return [];
  try {
    // A drive comes as `/C:/…`.
    return lines.map((line) =>
      decodeURIComponent(new URL(line).pathname).replace(/^\/(?=[a-z]:)/i, ''),
    );
  } catch {
    // Not an address after all: it is pasted as text.
    return [];
  }
}

/** Not `URL.canParse`: the webview of macOS 13 has none. */
function parses(value: string): boolean {
  try {
    return !!new URL(value);
  } catch {
    return false;
  }
}

export function note(text: string): NoteInput | null {
  const value = text.trim();
  if (!value) return null;
  const link = /^https?:\/\/\S+$/i.test(value) && parses(value);
  return link ? { kind: 'link', url: value } : { kind: 'text', text: value };
}

/** The text of a paste. A file copied on a Mac brings its name as text: that is none. */
export function written(data: DataTransfer): string {
  const text = data.getData('text/plain');
  if (!data.types?.includes('Files')) return text;
  // A spreadsheet or a word processor adds a picture of the text, which the webview names itself.
  const files = [...(data.files ?? [])];
  const [one] = files;
  const drawn = files.length === 1 && !!one && /^image\.\w+$/.test(one.name);
  return drawn && one.type.startsWith('image/') && text.trim() !== one.name ? text : '';
}
