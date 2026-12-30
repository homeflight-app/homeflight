// "Settings…" of the macOS menu bar, and the pages of the website, for the in-memory engine.
let pending = false;
const listeners = new Set<() => void>();

export const fakeMenu = {
  openPage: async () => {},
  openSettings: () => {
    pending = true;
    for (const listener of [...listeners]) listener();
  },
  takePendingSettings: async () => {
    const asked = pending;
    pending = false;
    return asked;
  },
  onOpenSettings: async (handler: () => void) => {
    listeners.add(handler);
    return () => {
      listeners.delete(handler);
    };
  },
};
