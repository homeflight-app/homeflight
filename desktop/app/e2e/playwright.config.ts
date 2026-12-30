import { defineConfig } from '@playwright/test';
import { fileURLToPath } from 'node:url';

const appDir = fileURLToPath(new URL('..', import.meta.url));
const baseURL = 'http://127.0.0.1:4173';

const viewport = (width: number, height: number) => ({ width, height });

export default defineConfig({
  testDir: '.',
  reporter: 'list',
  outputDir: 'test-results',
  timeout: 30_000,
  use: {
    baseURL,
  },
  projects: [
    {
      name: '360x560',
      use: { browserName: 'chromium', viewport: viewport(360, 560) },
    },
    {
      name: '480x720',
      use: { browserName: 'chromium', viewport: viewport(480, 720) },
    },
    {
      name: 'font-200',
      use: {
        browserName: 'chromium',
        viewport: viewport(360, 560),
        launchOptions: { args: ['--blink-settings=defaultFontSize=32'] },
      },
    },
  ],
  webServer: {
    command:
      'npm run build && npx vite preview --bypass-lock --host 127.0.0.1 --port 4173 --strictPort',
    cwd: appDir,
    url: baseURL,
    reuseExistingServer: false,
    timeout: 120_000,
  },
});
