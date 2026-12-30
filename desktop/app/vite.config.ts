import { svelte } from '@sveltejs/vite-plugin-svelte';
import { svelteTesting } from '@testing-library/svelte/vite';
import { defineConfig } from 'vitest/config';

export default defineConfig({
  plugins: [svelte(), svelteTesting()],
  resolve: {
    // On Windows a file URL's path starts with a slash before the drive letter.
    alias: {
      $i18n: new URL('../../i18n', import.meta.url).pathname.replace(/^\/(?=[A-Za-z]:)/, ''),
    },
  },
  // The oldest webview: that of macOS 13, and WebKitGTK of the same years.
  build: { target: ['safari16', 'chrome111'] },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ['**/src-tauri/**'] },
  },
  test: {
    environment: 'jsdom',
    exclude: ['**/node_modules/**', '**/dist/**', 'e2e/**'],
  },
});
