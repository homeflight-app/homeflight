import { expect, test, type Page } from '@playwright/test';
import { expectLayout, markOff } from './helpers';

async function paste(page: Page, text: string): Promise<void> {
  await page.evaluate((value) => {
    const data = new DataTransfer();
    data.setData('text/plain', value);
    window.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data }));
  }, text);
}

test('a click on a place sends and reaches delivered', async ({ page }) => {
  await page.goto('/');
  const place = page.getByRole('button', { name: 'Living room PC Photos' });
  await expect(place).toBeVisible();
  await expectLayout(page);
  await place.click();

  await expect(
    page.getByRole('heading', { name: '2 photos on their way to Living room PC' }),
  ).toBeVisible();
  await expect(page.getByRole('progressbar')).toBeVisible();
  await expectLayout(page);

  await expect(page.getByRole('heading', { name: 'All set.' })).toBeVisible();
  await expect(page.getByRole('region', { name: 'Today' }).getByText('Delivered')).toBeVisible();
  await expectLayout(page);
});

test('a destination that is off waits for it to turn on', async ({ page }) => {
  await page.goto('/');
  await markOff(page, 'My phone');
  await page.getByRole('button', { name: 'My phone' }).click();

  await expect(page.getByRole('heading', { name: 'My phone is not connected' })).toBeVisible();
  await expectLayout(page);
  await page.getByRole('button', { name: /^(Undo|Cancel)$/ }).click();
  await expect(page.getByRole('heading', { name: 'All set.' })).toBeVisible();
});

test('a pasted link asks where and goes', async ({ page }) => {
  await page.goto('/');
  await expect(page.getByRole('button', { name: 'My phone' })).toBeVisible();
  await paste(page, 'https://example.com/hello');

  await expect(page.getByRole('heading', { name: 'Where does it go?' })).toBeVisible();
  await expectLayout(page);
  await page.getByRole('button', { name: 'My phone' }).click();

  await expect(page.getByRole('heading', { name: 'A link on its way to My phone' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'All set.' })).toBeVisible();
  await expectLayout(page);
});
