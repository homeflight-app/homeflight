import { getCurrentWebview } from '@tauri-apps/api/webview';

/** Files dragged over the window, in CSS pixels from its corner. */
export type Drag =
  | { kind: 'over'; x: number; y: number }
  | { kind: 'drop'; paths: string[]; x: number; y: number }
  | { kind: 'leave' };

/** Calls `handler` while the user drags files over the window and when they drop them. */
export function onDrop(handler: (drag: Drag) => void): () => void {
  if (typeof window === 'undefined' || !('__TAURI_INTERNALS__' in window)) return () => {};
  let stopped = false;
  let unlisten: (() => void) | undefined;
  void getCurrentWebview()
    .onDragDropEvent(({ payload }) => {
      if (payload.type === 'leave') return handler({ kind: 'leave' });
      const x = payload.position.x / window.devicePixelRatio;
      const y = payload.position.y / window.devicePixelRatio;
      if (payload.type === 'drop') handler({ kind: 'drop', paths: payload.paths, x, y });
      else handler({ kind: 'over', x, y });
    })
    .then((stop) => {
      if (stopped) stop();
      else unlisten = stop;
    });
  return () => {
    stopped = true;
    if (unlisten) unlisten();
  };
}
