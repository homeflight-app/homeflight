import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Locator, type Page } from '@playwright/test';
import { expectLayout, markOff, startWithoutDestinations } from './helpers';

const WCAG = ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'];

// Each axe pass takes a while, and every screen gets one per theme.
test.describe.configure({ timeout: 120_000 });

declare global {
  interface Window {
    __answer: () => void;
  }
}

/**
 * The fake's other device waits for `__answer`, not 300 ms. A paused `page.clock` would stop axe.
 */
async function holdPairing(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const real = window.setTimeout.bind(window);
    let held: TimerHandler | undefined;
    window.setTimeout = ((fire: TimerHandler, ms?: number) => {
      if (ms !== 300) return real(fire, ms);
      held = fire;
      return 0;
    }) as typeof window.setTimeout;
    window.__answer = () => (held as () => void)();
  });
}

/** What Settings does with a theme; `null` is Automatic. */
async function choose(page: Page, theme: 'night' | null): Promise<void> {
  await page.evaluate((chosen) => {
    if (chosen) localStorage.setItem('hf.theme', chosen);
    else localStorage.removeItem('hf.theme');
    dispatchEvent(new Event('hf-theme'));
  }, theme);
}

/** No violation of WCAG 2.1 A and AA in the three themes, and nothing cut off. */
async function check(page: Page, what: string): Promise<void> {
  // Buttons that came by themselves are deaf for a moment.
  await expect(page.locator('.pin[inert], .buttons[inert]')).toHaveCount(0);
  // Midnight blue is only ever chosen by hand.
  for (const theme of ['light', 'dark', 'night'] as const) {
    const colorScheme = theme === 'light' ? 'light' : 'dark';
    await page.emulateMedia({ colorScheme, reducedMotion: 'reduce' });
    await choose(page, theme === 'night' ? theme : null);
    const { violations } = await new AxeBuilder({ page }).withTags(WCAG).analyze();
    const found = violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target).join(' ')}`);
    expect.soft(found, `${what}, ${theme}`).toEqual([]);
  }
  await choose(page, null);
  await page.emulateMedia({ colorScheme: 'light' });
  await expectLayout(page);
}

/** Whether the focused control shows where the focus is. */
async function expectRing(page: Page): Promise<void> {
  const unseen = await page.evaluate(() => {
    const active = document.activeElement;
    // A dialog that focused itself shows it on its buttons.
    if (!active || active === document.body || active.tagName === 'DIALOG') return null;
    for (const node of [active, active.closest('.field')]) {
      if (!node) continue;
      const style = getComputedStyle(node);
      const clear = style.outlineColor === 'rgba(0, 0, 0, 0)';
      if (style.outlineStyle !== 'none' && !clear) return null;
    }
    return active.outerHTML.slice(0, 120);
  });
  expect(unseen, 'focus without a ring').toBeNull();
}

/** Tabs until `target` has the focus; every stop on the way must show it. */
async function tabTo(page: Page, target: Locator): Promise<void> {
  await expect(target).toBeVisible();
  for (let i = 0; i < 40; i += 1) {
    await page.keyboard.press('Tab');
    await expectRing(page);
    if (await target.evaluate((node) => node === document.activeElement)) return;
  }
  throw new Error(`the keyboard does not reach ${target}`);
}

async function press(page: Page, target: Locator, key = 'Enter'): Promise<void> {
  await tabTo(page, target);
  await page.keyboard.press(key);
}

const button = (page: Page, name: string | RegExp) =>
  page.getByRole('button', { name, exact: typeof name === 'string' });
const heading = (page: Page, name: string | RegExp) => page.getByRole('heading', { name });

test('the first start, without the mouse', async ({ page }) => {
  await startWithoutDestinations(page);
  await holdPairing(page);
  await page.goto('/');
  await expect(button(page, 'Add')).toBeVisible();
  await check(page, 'first home');
  await press(page, button(page, 'Settings'));
  await press(page, button(page, /^Relay/));
  await check(page, 'first home, settings');
  await press(page, button(page, 'Done'));

  await page.evaluate(() => window.__fake.sendToApp(['/home/me/a.jpg']));
  await expect(heading(page, 'Add the device you want to send it to.')).toBeVisible();
  await check(page, 'first home, a photo waits');
  await press(page, button(page, 'Cancel'));
  await press(page, button(page, 'I have been invited'));
  await expect(page.getByRole('textbox')).toBeVisible();
  await check(page, 'invited');
  await page.keyboard.press('Escape');
  await press(page, button(page, 'Add'));
  await check(page, 'first add');
  await press(page, button(page, /^Mine/));
  await expect(page.locator('.qr svg')).toBeVisible();
  await check(page, 'first code');
  await press(page, button(page, 'Type the other device’s numbers'));
  await check(page, 'first code, typing');
  await press(page, button(page, 'Back'));
  await press(page, button(page, /^Mine/));
  await page.evaluate(() => window.__answer());
  await expect(heading(page, /show these pictures/)).toBeVisible();
  await expect(page.getByRole('img', { name: 'fox, moon, cactus, balloon' })).toBeVisible();
  await check(page, 'confirm');
  await press(page, button(page, 'Yes, the same'));
  await expect(button(page, 'Send to Kitchen PC')).toBeVisible();
  await check(page, 'home after pairing');
});

test('a send, without the mouse', async ({ page }) => {
  await page.goto('/');
  await expect(button(page, 'Send to My phone')).toBeVisible();
  await check(page, 'home');
  const spoken = page.locator('[aria-live]');
  await expect(spoken).toHaveCount(1);

  await press(page, button(page, 'Send to My phone'));
  const bar = page.getByRole('progressbar', { name: 'From This computer to My phone' });
  await expect(bar).toHaveAttribute('aria-valuenow', /\d+/);
  await expect(spoken).toContainText('50 %');
  await check(page, 'sending');
  await expect(heading(page, 'All set.')).toBeVisible();
  await check(page, 'delivered');

  await markOff(page, 'My phone');
  await press(page, button(page, 'Send to My phone'));
  await expect(heading(page, 'My phone is not connected')).toBeVisible();
  await expect(bar).not.toHaveAttribute('aria-valuenow');
  await press(page, button(page, /^(Undo|Cancel)$/));
  // One region says both, so they do not talk over each other.
  await expect(page.locator('[role=status], [role=alert]')).toHaveCount(0);
  await expect(spoken).toContainText(/All set\.\s+Sending cancelled/);
  await press(page, button(page, 'Send to My phone'));
  await expect(heading(page, 'My phone is not connected')).toBeVisible();
  await check(page, 'waiting');
  // With it still waiting, the failure would be one row of two.
  await press(page, button(page, /^(Undo|Cancel)$/));

  await page.evaluate(() => window.__fake.failNext());
  await press(page, button(page, 'Send to Living room PC Photos'));
  await expect(button(page, 'Send again')).toBeVisible();
  await check(page, 'failed');
});

test('a person: invite, the first send, undo, the end', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await holdPairing(page);
  await page.goto('/');
  await press(page, button(page, 'Add'));
  await check(page, 'add');
  await press(page, button(page, /^Mine/));
  await check(page, 'add, which');
  await press(page, button(page, 'A phone or a tablet'));
  await expect(page.locator('.qr svg')).toBeVisible();
  await check(page, 'add, code');
  await press(page, button(page, 'Back'));
  await press(page, button(page, 'Back'));

  await press(page, button(page, /^Someone else’s/));
  const name = page.getByRole('textbox', { name: 'Name of their device' });
  await expect(name).toBeFocused();
  await page.keyboard.type('Ana');
  await check(page, 'invite, name');
  await page.keyboard.press('Enter');
  await check(page, 'invite, way');
  await press(page, button(page, /Give them a code/));
  await expect(page.getByRole('img', { name: /Code for Ana/ })).toBeVisible();
  await check(page, 'invite, here');
  await page.keyboard.press('Escape');
  await press(page, button(page, /Send a link/));
  await expect(button(page, 'Copy link')).toBeFocused();
  await check(page, 'invite, link');
  await page.keyboard.press('Enter');
  await expect(button(page, 'Done')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(heading(page, 'Waiting for the invitation for Ana to be opened')).toBeVisible();
  await check(page, 'home, invitation open');
  await page.evaluate(async () => {
    const [open] = await window.__fake.invitations();
    window.__fake.opened(open.id);
  });
  await expect(heading(page, 'Does Ana show these pictures?')).toBeVisible();
  await check(page, 'confirm, a person');
  await press(page, button(page, 'Yes, the same'));

  await expect(button(page, 'Send to Ana')).toBeVisible();
  await page.evaluate(() => window.__fake.firstSend(['beach.jpg']));
  const dialog = page.getByRole('dialog', { name: /Bea wants to send you/ });
  await expect(dialog).toBeFocused();
  await check(page, 'first send');
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await press(page, button(page, /Waiting for your answer, Answer/));
  await press(page, button(page, 'Accept'));
  await expect(dialog).toBeHidden();

  await press(page, button(page, 'Send to Ana'));
  await expect(button(page, 'Undo')).toBeFocused();
  await expectRing(page);
  await check(page, 'holding');
  await page.keyboard.press('Escape');
  await expect(page.locator('[aria-live]')).toContainText('Sending cancelled');

  await page.evaluate(() => window.__fake.endedBy('Bea'));
  await expect(button(page, 'Remove Bea')).toBeVisible();
  await check(page, 'home, ended');
  await press(page, button(page, 'Settings'));
  await expect(button(page, 'Remove Bea')).toBeVisible();
  await check(page, 'settings, ended');
});

test('settings and removing a destination, without the mouse', async ({ page }) => {
  await page.goto('/');
  await press(page, button(page, 'Settings'));
  await expect(button(page, /^Photos/)).toBeVisible();
  await check(page, 'settings');

  await press(page, button(page, /^Name Living room PC/));
  await expectRing(page);
  await check(page, 'settings, name');
  await page.keyboard.press('Escape');

  await press(page, button(page, /^Photos/));
  await press(page, button(page, 'Remove'), 'Space');
  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  await check(page, 'remove a folder');
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(button(page, 'Remove')).toBeFocused();

  await press(page, button(page, /^My phone/));
  await check(page, 'one destination');
  await press(page, button(page, 'Remove from your devices'));
  await check(page, 'remove a destination');
  await press(page, dialog.getByRole('button', { name: 'Cancel' }));
  await expect(dialog).toBeHidden();
  await expect(button(page, 'Remove from your devices')).toBeFocused();
  await page.keyboard.press('Enter');
  await press(page, dialog.getByRole('button', { name: 'Remove' }));
  await expect(page.getByText('My phone')).toHaveCount(0);

  await press(page, button(page, /^Advanced/));
  await check(page, 'advanced');
  await press(page, button(page, /^Relay/));
  await tabTo(page, page.getByRole('radio', { name: /^Homeflight/ }));
  await page.keyboard.press('ArrowDown');
  await expect(page.getByRole('textbox', { name: 'Relay address' })).toBeVisible();
  await check(page, 'advanced, relay');
  await page.keyboard.press('Escape');
  await expect(button(page, /^Advanced/)).toBeFocused();
  await press(page, button(page, /^Quit/));
  await check(page, 'quit');
});

test('forced colours keep the words and the flight line', async ({ page }) => {
  await page.emulateMedia({ forcedColors: 'active' });
  await page.goto('/');
  await markOff(page, 'My phone');
  await button(page, 'Send to My phone').click();
  await expect(page.getByText('Waiting', { exact: true })).toBeVisible();
  await expect(page.getByRole('progressbar')).toBeVisible();
  await expectLayout(page);
});
