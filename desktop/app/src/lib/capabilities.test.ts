import { expect, it } from 'vitest';
import capability from '../../src-tauri/capabilities/default.json';

const sources = import.meta.glob<string>(['../**/*.{ts,svelte}', '!../**/*.test.ts'], {
  query: '?raw',
  import: 'default',
  eager: true,
});

// Outside `core:default` a call without its permission is refused, which no test with a fake window sees.
it('every_window_call_of_the_page_is_allowed', () => {
  const src = Object.values(sources).join('\n');
  const calls = [...src.matchAll(/\bcurrent\.([a-zA-Z]+)\(/g)].map((call) => call[1]!);
  const free = ['isVisible', 'onCloseRequested'];
  const asked = calls.filter((call) => !free.includes(call));
  expect(asked).toContain('destroy');
  for (const call of asked) {
    const name = call.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
    expect(capability.permissions).toContain(`core:window:allow-${name}`);
  }
});
