import { expect, test, type Locator, type Page } from '@playwright/test';
import { expectLayout } from './helpers';

const PHOTOS = ['beach.jpg', 'sunset.jpg'];

test('invite a person, their first send is accepted, they end it', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await page.goto('/');
  await page.getByRole('button', { name: 'Add' }).click();
  await page.getByRole('button', { name: /^Someone else’s/ }).click();
  await page.getByRole('textbox', { name: 'Name of their device' }).fill('Ana');
  await page.getByRole('textbox').press('Enter');
  await page.getByRole('button', { name: /Send a link/ }).click();
  await page.getByRole('button', { name: 'Copy link' }).click();
  await page.getByRole('button', { name: 'Done' }).click();
  await page.evaluate(async () => {
    const [open] = await window.__fake.invitations();
    window.__fake.opened(open.id);
  });
  await page.getByRole('button', { name: 'Yes, the same' }).click();
  await expect(page.getByRole('button', { name: 'Send to Ana', exact: true })).toBeVisible();

  await page.evaluate((names) => window.__fake.firstSend(names), PHOTOS);
  const dialog = page.getByRole('dialog', { name: /Bea wants to send you 2 photos/ });
  await expect(dialog).toBeFocused();
  await expectLayout(page);
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await page.getByRole('button', { name: /Waiting for your answer, Answer/ }).click();
  await page.keyboard.press('Tab');
  await expect(page.getByRole('button', { name: 'No, thanks' })).toBeFocused();
  await page.getByRole('button', { name: 'Accept' }).click();
  await expect(dialog).toBeHidden();
  await expect(
    page.getByRole('button', { name: /2 photos from Bea, Received, Downloads/ }),
  ).toBeVisible();

  await page.evaluate(() => window.__fake.endedBy('Bea'));
  await expect(page.getByText('Bea no longer receives sends from you')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Send to Bea', exact: true })).toBeHidden();
  await expectLayout(page);
  await page.getByRole('button', { name: 'Remove Bea' }).click();
  await expect(page.getByText('Bea no longer receives sends from you')).toBeHidden();
});

/** A click and an Enter meant for what was there before the question came. */
async function stray(page: Page, button: Locator): Promise<void> {
  const box = (await button.boundingBox())!;
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await button.evaluate((node: HTMLElement) => node.focus());
  await page.keyboard.press('Enter');
}

/** The app's clock stands still until the test moves it. */
async function stopped(page: Page): Promise<void> {
  await page.clock.install({ time: 0 });
  await page.goto('/');
  await expect(page.getByRole('button', { name: 'My phone' })).toBeVisible();
  await page.clock.pauseAt(60_000);
}

test('a first send that comes by itself is deaf at first, not one opened', async ({ page }) => {
  await stopped(page);
  await page.evaluate((names) => window.__fake.firstSend(names), PHOTOS);
  const dialog = page.getByRole('dialog', { name: /Bea wants to send you 2 photos/ });
  const accept = page.getByRole('button', { name: 'Accept' });
  await expect(accept).toBeVisible();
  await page.clock.runFor(100);
  await stray(page, accept);
  await expect(dialog).toBeVisible();
  await page.clock.runFor(600);
  await expect(page.locator('.buttons[inert]')).toHaveCount(0);

  // Put off and opened from its row: it answers at once.
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: /Waiting for your answer, Answer/ }).click();
  await accept.click({ timeout: 2000 });
  await expect(dialog).toBeHidden();
});

test('the pictures and their Close come deaf under the finger', async ({ page }) => {
  await stopped(page);
  await page.evaluate(async () => {
    const answered: boolean[] = [];
    Object.assign(window, { __answered: answered });
    // The other side never answers: the page stays.
    window.__fake.pairConfirm = (_, yes) => {
      answered.push(yes);
      return new Promise<void>(() => {});
    };
    const id = await window.__fake.pairStart({
      kind: 'invitePerson',
      by: 'link',
      folder: null,
      nameHint: 'Ana',
    });
    window.__fake.opened(id);
  });
  const answered = () =>
    page.evaluate(() => (window as unknown as { __answered: boolean[] }).__answered);
  const yes = page.getByRole('button', { name: 'Yes, the same' });
  await expect(yes).toBeVisible();
  await page.clock.runFor(100);
  await stray(page, yes);
  expect(await answered()).toEqual([]);
  await page.clock.runFor(600);
  await yes.click({ timeout: 2000 });
  expect(await answered()).toEqual([true]);

  const close = page.getByRole('button', { name: 'Close' });
  await expect(close).toBeVisible();
  await page.clock.runFor(100);
  await stray(page, close);
  await expect(close).toBeVisible();
  await page.clock.runFor(600);
  await close.click({ timeout: 2000 });
  await expect(close).toBeHidden();
});
