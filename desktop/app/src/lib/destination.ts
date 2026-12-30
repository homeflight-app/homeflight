import type { Destination } from './api/types';

/** How a destination is called on every screen: its device's name, and the folder when it is one. */
export function destinationTitle(destination: Destination): string {
  return destination.kind === 'ownFolder' && destination.folder
    ? `${destination.name} · ${destination.folder}`
    : destination.name;
}
