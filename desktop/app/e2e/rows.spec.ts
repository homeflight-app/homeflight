import { expect, test } from '@playwright/test';
import { expectLayout } from './helpers';

const PHOTOS = ['a.jpg', 'b.jpg', 'c.jpg', 'd.jpg', 'e.jpg'];

test('a row is one button: a sent link opens a sheet, a key closes it', async ({ page }) => {
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Send to' })).toBeVisible();
  await page.evaluate(() =>
    window.__fake.sendNote('fedcba9876543210', { kind: 'link', url: 'https://example.org/a' }),
  );
  await page.evaluate(() => window.__fake.receive(['z.pdf']));
  const row = page.getByRole('button', { name: /Link to/ });
  await expect(row).toBeVisible();
  await row.focus();
  await page.keyboard.press('Enter');
  const sheet = page.getByRole('dialog');
  await expect(sheet).toContainText('example.org');
  await expectLayout(page);
  await page.keyboard.press('Escape');
  await expect(sheet).toBeHidden();
  await expect(row).toBeFocused();
});

test('from 700 wide a row of photos shows five and a hairline', async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 700 });
  await page.goto('/');
  await page.evaluate((names) => {
    window.__fake.receive(['z.pdf']);
    window.__fake.receive(names);
  }, PHOTOS);
  const first = page.getByRole('button', { name: /5 photos from/ });
  await expect(first.locator('img')).toHaveCount(5);
  await expect(first.locator('img').last()).toBeVisible();
  const line = (at: string) =>
    page
      .getByRole('button', { name: at })
      .evaluate((row) => getComputedStyle(row, '::before').borderBottomWidth);
  expect(await line('5 photos from')).toBe('1px');
  await page.setViewportSize({ width: 480, height: 720 });
  await expect(first.locator('img').last()).toBeHidden();
  await expectLayout(page);
});
