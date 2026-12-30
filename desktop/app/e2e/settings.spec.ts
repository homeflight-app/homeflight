import { expect, test, type Locator } from '@playwright/test';
import { expectLayout } from './helpers';

test('one screen: name, folders, a destination, advanced', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings' }).click();
  await expect(page.getByRole('heading', { name: 'Settings' })).toBeVisible();
  await expectLayout(page);

  await page.getByRole('button', { name: /^Name Living room PC/ }).click();
  await page.getByRole('textbox').fill('Study PC');
  await page.getByRole('textbox').press('Enter');
  await expect(page.getByRole('button', { name: /^Name Study PC/ })).toBeVisible();

  await page.getByRole('button', { name: 'Add folder' }).click();
  await expect(page.getByText('/home/me/Pictures', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: /^Photos/ }).click();
  await expectLayout(page);
  await page.getByRole('button', { name: 'Remove' }).click();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  await expectLayout(page);
  await dialog.getByRole('button', { name: 'Remove' }).click();
  await expect(page.getByText('/home/me/Pictures/Photos')).toHaveCount(0);

  await page.getByRole('button', { name: /^My phone/ }).click();
  await page.getByLabel('Name').fill('Study phone');
  await page.getByLabel('Name').press('Enter');
  await expect(page.getByRole('heading', { name: 'Study phone' })).toBeVisible();
  await expectLayout(page);
  await page.getByRole('button', { name: 'Remove from your devices' }).click();
  await expect(
    dialog.getByText('If you have lost it, remove it on your other devices too.'),
  ).toBeVisible();
  await expectLayout(page);
  await dialog.getByRole('button', { name: 'Remove' }).click();
  await expect(page.getByText('Study phone')).toHaveCount(0);

  await page.getByRole('button', { name: /^Advanced/ }).click();
  await expectLayout(page);
  await page.getByRole('button', { name: 'Back' }).click();
  await page.getByLabel('Language').selectOption('es');
  await expect(page.getByRole('heading', { name: 'Ajustes' })).toBeVisible();
  await expectLayout(page);
  await page.getByRole('button', { name: 'Listo' }).click();
  await expect(page.getByRole('button', { name: 'Ajustes' })).toBeFocused();
});

test('from 700 wide it is a box over Home: Esc and a tap outside close it', async ({
  page,
}, info) => {
  test.skip(info.project.name === 'font-200', 'the box grows with the text');
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto('/');
  const gear = page.getByRole('button', { name: 'Settings' });
  await gear.click();
  const box = await page.locator('.screen main').boundingBox();
  expect(box!.width).toBeCloseTo(540, 0);
  await page.mouse.click(box!.x / 2, 400);
  await expect(page.getByRole('heading', { name: 'Settings' })).toHaveCount(0);
  await expect(gear).toBeFocused();
  await gear.click();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('heading', { name: 'Settings' })).toHaveCount(0);
  await expect(gear).toBeFocused();
});

test('an address with a space is badly written, whatever the browser makes of it', async ({
  page,
}) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings' }).click();
  await page.getByRole('button', { name: /^Advanced/ }).click();
  await page.getByRole('button', { name: /^Relay/ }).click();
  await page.getByRole('radio', { name: /^Another relay/ }).check();
  await page.getByRole('textbox').fill('my relay');
  await page.getByRole('textbox').press('Enter');
  await expect(page.getByText('This address is not valid')).toBeVisible();
  await expect(page.getByRole('button', { name: /^Relay Homeflight/ })).toBeVisible();
  await expectLayout(page);
});

test('a click on the word Theme or Language is a click on its list', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings' }).click();
  for (const name of ['Theme', 'Language']) {
    const word = page.getByText(name, { exact: true });
    await word.scrollIntoViewIfNeeded();
    const box = (await word.boundingBox())!;
    const hit = await page.evaluate(
      ([x, y]) => document.elementFromPoint(x!, y!)?.getAttribute('aria-label'),
      [box.x + 2, box.y + box.height / 2],
    );
    expect(hit).toBe(name);
  }
});

test('who left keeps the margin in Settings and has none of its own on Home', async ({ page }) => {
  await page.goto('/');
  await expect(page.getByRole('button', { name: 'My phone' })).toBeVisible();
  await page.evaluate(() => {
    window.__fake.firstSend(['a.jpg']);
    window.__fake.endedBy('Bea');
  });
  await page.keyboard.press('Escape');
  // How far the name starts from the edge of its row, and from the edge of what is above.
  const left = async (at: Locator) => (await at.boundingBox())!.x;
  const ended = page.locator('.ended');
  const title = ended.locator('.title');
  await expect(title).toBeVisible();
  const heading = page.getByRole('heading', { name: 'Send to' });
  expect(await left(title)).toBeCloseTo(await left(heading), 0);

  await page.getByRole('button', { name: 'Settings' }).click();
  const inGroup = page.getByRole('dialog').or(page.locator('.screen')).locator('.ended').first();
  await expect(inGroup).toBeVisible();
  const inset = (await left(inGroup.locator('.title'))) - (await left(inGroup.locator('.row')));
  expect(inset).toBeGreaterThan(8);
});
