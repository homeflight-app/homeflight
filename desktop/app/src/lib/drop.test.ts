import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { onDrop } from './drop';

type Heard = (event: { payload: unknown }) => void;

const listen = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({ onDragDropEvent: listen }),
}));

let heard: Heard;
const stop = vi.fn();

beforeEach(() => {
  vi.stubGlobal('__TAURI_INTERNALS__', {});
  vi.stubGlobal('devicePixelRatio', 2);
  stop.mockClear();
  listen.mockReset().mockImplementation(async (handler: Heard) => {
    heard = handler;
    return stop;
  });
});

afterEach(() => vi.unstubAllGlobals());

it('a_drop_at_twice_the_scale_comes_with_its_paths_in_css_pixels', () => {
  const handler = vi.fn();
  onDrop(handler);
  const paths = ['/home/me/a.jpg', '/home/me/b c.pdf'];
  const position = { x: 300, y: 90 };
  heard({ payload: { type: 'enter', paths, position } });
  heard({ payload: { type: 'over', position: { x: 301, y: 91 } } });
  heard({ payload: { type: 'drop', paths, position } });
  heard({ payload: { type: 'leave' } });
  expect(handler.mock.calls.map(([drag]) => drag)).toStrictEqual([
    { kind: 'over', x: 150, y: 45 },
    { kind: 'over', x: 150.5, y: 45.5 },
    { kind: 'drop', paths, x: 150, y: 45 },
    { kind: 'leave' },
  ]);
});

it('unlisten_stops_the_listener', async () => {
  const end = onDrop(() => {});
  await Promise.resolve();
  expect(stop).not.toHaveBeenCalled();
  end();
  expect(stop).toHaveBeenCalledOnce();
});

it('unlisten_before_the_listener_is_there_stops_it_when_it_comes', async () => {
  onDrop(() => {})();
  await vi.waitFor(() => expect(stop).toHaveBeenCalledOnce());
});
