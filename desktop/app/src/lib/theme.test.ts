import { expect, it, vi } from 'vitest';
// The script of <head>, as text: it is not a module.
import boot from '../../public/theme.js?raw';

it('the_choice_wins_over_the_system_and_is_kept', async () => {
  let dark = true;
  let changed = () => {};
  vi.stubGlobal('matchMedia', () => ({
    get matches() {
      return dark;
    },
    addEventListener: (_: string, listener: () => void) => (changed = listener),
  }));
  new Function(boot)();
  const { chooseTheme, theme } = await import('./theme.svelte');
  const shown = () => document.documentElement.dataset.theme;
  expect([theme.chosen, shown()]).toEqual(['system', 'dark']);

  chooseTheme('light');
  expect([theme.chosen, shown(), localStorage.getItem('hf.theme')]).toEqual([
    'light',
    'light',
    'light',
  ]);

  // The next start reads what was kept.
  vi.resetModules();
  expect((await import('./theme.svelte')).theme.chosen).toBe('light');

  chooseTheme('night');
  expect([shown(), localStorage.getItem('hf.theme')]).toEqual(['night', 'night']);
  vi.resetModules();
  expect((await import('./theme.svelte')).theme.chosen).toBe('night');

  chooseTheme('system');
  expect([shown(), localStorage.getItem('hf.theme')]).toEqual(['dark', null]);
  dark = false;
  changed();
  expect(shown()).toBe('light');
  vi.unstubAllGlobals();
});
