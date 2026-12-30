import { expect, test } from '@playwright/test';
import { expectLayout, markOff } from './helpers';

test('several pending things are rows with a sheet each, then one again', async ({ page }) => {
  await page.goto('/');
  await expect(page.getByRole('heading', { name: 'Send to' })).toBeVisible();
  await markOff(page, 'My phone');
  await page.evaluate(async () => {
    for (const file of ['a.jpg', 'b.pdf']) {
      await window.__fake.sendFiles('fedcba9876543210', [`/home/me/${file}`]);
    }
  });
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('2 things pending');
  await expectLayout(page);
  const row = page.getByRole('button', { name: /Not connected/ }).first();
  await row.click();
  const sheet = page.getByRole('dialog');
  await expect(sheet).toContainText('It will be sent when the device connects.');
  await page.keyboard.press('Escape');
  await expect(sheet).toBeHidden();
  await row.click();
  await page.mouse.click(5, 5);
  await expect(sheet).toBeHidden();
  await row.click();
  await sheet.getByRole('button', { name: 'Cancel sending' }).click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('My phone is not connected');
  await expectLayout(page);
});
