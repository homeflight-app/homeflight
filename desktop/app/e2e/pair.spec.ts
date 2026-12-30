import { expect, test } from '@playwright/test';
import { expectLayout, holdPairing } from './helpers';

test('from Add: the code and numbers on one page, typing them, and back', async ({ page }) => {
  await holdPairing(page);
  await page.goto('/');
  await page.getByRole('button', { name: 'Add', exact: true }).click();
  await expectLayout(page);
  await page.getByRole('button', { name: /^Mine/ }).click();
  await expectLayout(page);
  await page.getByRole('button', { name: 'A phone or a tablet' }).click();
  await expect(page.locator('.qr svg')).toBeVisible();
  await expect(page.locator('.nine')).toHaveText(/^\d{3} \d{3} \d{3}$/);
  await expectLayout(page);
  await page.getByRole('button', { name: 'Type the other device’s numbers' }).click();
  await expect(page.getByRole('textbox')).toBeFocused();
  await expectLayout(page);
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'A phone or a tablet' }).click();
  await page.getByRole('button', { name: 'Back' }).click();
  await expect(page.getByRole('heading', { name: 'Which device is it?' })).toBeVisible();
});
