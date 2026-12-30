// The files that the in-memory engine knows.
import type { PathInfo } from './types';

const FILE_SIZES: Record<string, number> = {
  '/home/me/Pictures/beach.jpg': 2_400_000,
  '/home/me/Pictures/sunset.jpg': 3_100_000,
};

export function pathInfo(path: string): PathInfo {
  if (path.endsWith('/') || path.endsWith('\\')) {
    return { path, bytes: 0, isDir: true, readable: true };
  }
  return { path, bytes: FILE_SIZES[path] ?? 0, isDir: false, readable: true };
}
