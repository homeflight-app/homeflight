// What `tauri.ts` passes to Rust, checked against the signatures in the Rust sources: a command
// with a wrongly named argument fails only when the app runs.
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { tauri } from './tauri';

const invoke = vi.hoisted(() =>
  vi.fn<(command: string, args?: unknown) => Promise<unknown>>(async () => undefined),
);
const listen = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen }));

const RUST = Object.values(
  import.meta.glob('../../../src-tauri/src/**/*.rs', {
    query: '?raw',
    import: 'default',
    eager: true,
  }) as Record<string, string>,
).join('\n');

/** What Tauri hands a command by itself: the page names none of these. */
const INJECTED = /^(tauri::)?(State|AppHandle|Window|WebviewWindow|Webview)\b/;

/** The parameters of a signature, split at its top-level commas. */
function split(params: string): string[] {
  const all = [''];
  let depth = 0;
  for (const c of params) {
    if ('<(['.includes(c)) depth += 1;
    if ('>)]'.includes(c)) depth -= 1;
    if (c === ',' && depth === 0) all.push('');
    else all[all.length - 1] += c;
  }
  return all.map((one) => one.trim()).filter(Boolean);
}

/** Each command and the argument names Tauri reads for it: its parameters in camelCase. */
function commands(): Map<string, string[]> {
  const found = new Map<string, string[]>();
  const signature =
    /#\[tauri::command\]\s*(?:#\[[^\]]*\]\s*(?:\/\/[^\n]*)?\s*)*pub (?:async )?fn (\w+)\s*\(([^)]*)\)/g;
  for (const [, name, params] of RUST.matchAll(signature)) {
    const named = split(params!).flatMap((param) => {
      const [arg, type] = param.split(/:(.*)/s).map((part) => part.trim());
      if (INJECTED.test(type!)) return [];
      return [arg!.replace(/_(\w)/g, (_, letter: string) => letter.toUpperCase())];
    });
    found.set(name!, named);
  }
  return found;
}

type Call = (...args: unknown[]) => unknown;

/** The methods that only listen. */
const EVENTS = ['onSendFiles', 'onOpenSettings', 'onQuitAsked', 'onQuitRequested', 'onEvent'];

beforeEach(() => {
  invoke.mockClear();
  listen.mockReset().mockResolvedValue(() => {});
});

describe('tauri.ts', () => {
  const expected = commands();

  it('reads_every_command_of_the_rust_sources', () => {
    expect(expected.size).toBe(RUST.match(/^#\[tauri::command\]/gm)?.length);
    expect(expected.get('send_files')).toEqual(['to', 'files']);
  });

  it('each_call_passes_the_arguments_its_command_expects_each_in_its_place', async () => {
    const called: string[] = [];
    for (const [method, call] of Object.entries(tauri) as [string, Call][]) {
      if (EVENTS.includes(method)) continue;
      invoke.mockClear();
      // Which command it is, then again with a value that says which argument it is.
      await call();
      const command = invoke.mock.calls[0]![0] as string;
      const names = expected.get(command);
      expect(names, `${method}: there is no command ${command}`).toBeDefined();
      invoke.mockClear();
      await call(...names!.map((name) => `the ${name}`));
      const passed = (invoke.mock.calls[0]![1] ?? {}) as Record<string, unknown>;
      expect(passed, `${method} -> ${command}`).toStrictEqual(
        Object.fromEntries(names!.map((name) => [name, `the ${name}`])),
      );
      called.push(command);
    }
    expect(called.sort()).toEqual([...expected.keys()].sort());
  });

  it('listens_to_the_events_rust_emits', () => {
    for (const method of EVENTS) void (tauri as unknown as Record<string, Call>)[method]!(() => {});
    const names = listen.mock.calls.map(([name]) => name as string);
    expect(names).toEqual(['send-files', 'open-settings', 'quit-asked', 'quit-requested', 'hf']);
    for (const name of names)
      expect(RUST, name).toMatch(new RegExp(`emit(_to)?\\((WINDOW, )?"${name}"`));
  });

  it('an_event_reaches_its_handler_until_it_stops_listening', async () => {
    const stop = vi.fn();
    let heard: (event: { payload: unknown }) => void = () => {};
    listen.mockImplementation(async (_: string, handler: typeof heard) => {
      heard = handler;
      return stop;
    });
    const handler = vi.fn();
    const end = tauri.onEvent(handler);
    heard({ payload: { kind: 'device' } });
    expect(handler).toHaveBeenCalledWith({ kind: 'device' });
    await vi.waitFor(() => expect(listen).toHaveBeenCalled());
    await Promise.resolve();
    end();
    expect(stop).toHaveBeenCalledOnce();
  });

  it('stopping_before_the_listener_is_there_still_stops_it', async () => {
    const stop = vi.fn();
    listen.mockResolvedValue(stop);
    tauri.onEvent(() => {})();
    await vi.waitFor(() => expect(stop).toHaveBeenCalledOnce());
  });
});
