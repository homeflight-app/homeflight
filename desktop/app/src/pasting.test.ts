// WebKit gives the Edit menu's Paste, which holds ⌘V, to a page with no field in focus only when the
// page takes `beforepaste`.
import { cleanup, render, screen } from '@testing-library/svelte';
import { afterEach, expect, it } from 'vitest';
import App from './App.svelte';

const before = () => new Event('beforepaste', { bubbles: true, cancelable: true });

afterEach(cleanup);

it('paste_is_for_the_page_also_outside_a_field', async () => {
  render(App);
  await screen.findByRole('button', { name: 'Settings' });
  expect(document.body.dispatchEvent(before())).toBe(false);
  cleanup();
  expect(document.body.dispatchEvent(before())).toBe(true);
});
