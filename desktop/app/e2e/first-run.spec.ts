import { expect, test } from '@playwright/test';
import { expectLayout, startWithoutDestinations } from './helpers';

test('the first run pairs a new device', async ({ page }) => {
  await startWithoutDestinations(page);
  // The fake's other device answers in 300 ms: hold the clock to look at the code first.
  await page.clock.install({ time: 0 });
  await page.clock.pauseAt(1000);
  await page.goto('/');

  await expect(page.getByRole('heading', { name: 'Add your first device.' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'I have been invited' })).toBeVisible();
  await expectLayout(page);
  await page.getByRole('button', { name: 'Add', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Whose device is it?' })).toBeVisible();
  await expectLayout(page);
  await page.getByRole('button', { name: /^Mine/ }).click();
  await expect(page.locator('.qr svg')).toBeVisible();
  await expect(page.getByText('123 456 789')).toBeVisible();
  await expectLayout(page);

  await page.clock.runFor(1000);
  await expect(
    page.getByRole('heading', { name: 'Does Kitchen PC show these pictures?' }),
  ).toBeVisible();
  await expect(page.getByRole('button', { name: 'No', exact: true })).toBeVisible();
  await expectLayout(page);
  await page.getByRole('button', { name: 'Yes, the same' }).click();

  await expect(page.getByRole('button', { name: 'Send to Kitchen PC' })).toBeFocused();
  await expect(page.getByText(/You can close this window/)).toBeVisible();
  await expectLayout(page);
});

test('one’s own relay is chosen before the first pairing', async ({ page }) => {
  await startWithoutDestinations(page);
  await page.goto('/');
  const gear = page.getByRole('button', { name: 'Settings' });
  await gear.click();
  await expect(page.getByRole('heading', { name: 'Settings' })).toBeVisible();
  await expectLayout(page);
  await expect(page.getByRole('switch')).toHaveCount(0);
  await page.getByRole('button', { name: /^Relay/ }).click();
  await page.getByRole('radio', { name: /^Another relay/ }).check();
  await page.getByRole('textbox', { name: 'Relay address' }).fill('relay.example.org');
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await expect(page.getByText('Connected to relay.example.org')).toBeVisible();
  await expectLayout(page);
  await page.getByLabel('Language').selectOption('es');
  await expect(page.getByRole('heading', { name: 'Ajustes' })).toBeVisible();
  await expectLayout(page);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('button', { name: 'Ajustes' })).toBeFocused();
  await expect(page.getByRole('button', { name: 'Añadir' })).toBeVisible();
  await expectLayout(page);
  const relay = await page.evaluate(async () => (await window.__fake.device()).relayUrl);
  expect(relay).toBe('https://relay.example.org');
});

test('a relay that fails with Settings closed is said on Home and in the sheet', async ({
  page,
}) => {
  await startWithoutDestinations(page);
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings' }).click();
  await page.evaluate(() => {
    window.__fake.setRelay = () =>
      new Promise((_, no) => window.addEventListener('no-relay', () => no({ code: 'offline' })));
  });
  await page.getByRole('button', { name: /^Relay/ }).click();
  await page.getByRole('radio', { name: /^Another relay/ }).check();
  await page.getByRole('textbox', { name: 'Relay address' }).fill('relay.example.org');
  await page.getByRole('button', { name: 'Connect', exact: true }).click();
  await page.keyboard.press('Escape');
  await expect(page.getByText('Connecting…')).toBeVisible();
  await page.getByRole('button', { name: 'Add', exact: true }).click();
  const sheet = page.getByRole('dialog');
  await expect(sheet.getByText('Connecting…')).toBeVisible();
  await page.getByRole('button', { name: /^Mine/ }).click();
  await page.evaluate(() => window.dispatchEvent(new Event('no-relay')));
  await expect(sheet.getByText(/Homeflight’s will be used/)).toBeVisible();
  await expectLayout(page);
  await expect(page.locator('.qr')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(sheet).toHaveCount(0);
  await expect(page.getByText(/Homeflight’s will be used/)).toBeVisible();
  await expectLayout(page);
  await page.getByRole('button', { name: 'Add', exact: true }).click();
  await page.getByRole('button', { name: /^Mine/ }).click();
  await expect(page.locator('.qr svg')).toBeVisible();
});

test('the gear of the first Home is level with the bird and its ring is whole', async ({
  page,
}) => {
  await startWithoutDestinations(page);
  await page.goto('/');
  const gear = page.getByRole('button', { name: 'Settings' });
  await expect(gear).toBeVisible();
  await page.keyboard.press('Tab');
  await expect(gear).toBeFocused();
  const { off, over, top } = await gear.evaluate((button) => {
    const middle = (node: Element) => {
      const box = node.getBoundingClientRect();
      return box.top + box.height / 2;
    };
    const style = getComputedStyle(button);
    const ring = parseFloat(style.outlineWidth) + parseFloat(style.outlineOffset);
    const box = button.getBoundingClientRect();
    return {
      off: middle(button) - middle(button.previousElementSibling!),
      over: box.right + ring - document.documentElement.clientWidth,
      top: box.top - ring,
    };
  });
  expect(Math.abs(off)).toBeLessThanOrEqual(1);
  expect(over).toBeLessThanOrEqual(0);
  expect(top).toBeGreaterThanOrEqual(0);
});

test('files wait for the first device, and the focus goes back where it was', async ({ page }) => {
  await startWithoutDestinations(page);
  await page.goto('/');
  const add = page.getByRole('button', { name: 'Add', exact: true });
  await expect(add).toBeVisible();
  await page.evaluate(() => window.__fake.sendToApp(['/home/me/a.jpg', '/home/me/b.jpg']));
  const where = page.getByRole('heading', { name: 'Add the device you want to send it to.' });
  await expect(where).toBeVisible();
  await expect(page.getByText('2 photos').last()).toBeVisible();
  await expectLayout(page);
  for (const opener of [add, page.getByRole('button', { name: 'I have been invited' })]) {
    await opener.focus();
    await page.keyboard.press('Enter');
    await expect(page.getByRole('dialog')).toBeVisible();
    await expectLayout(page);
    await page.keyboard.press('Escape');
    await expect(opener).toBeFocused();
  }
  await add.click();
  await page.getByRole('button', { name: /^Mine/ }).click();
  await page.getByRole('button', { name: 'Yes, the same' }).click();
  await expect(page.getByRole('heading', { name: 'Where does it go?' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Send to Kitchen PC' })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('heading', { name: 'Where does it go?' })).toHaveCount(0);
  await expect(page.getByText(/2 photos/).first()).toBeVisible();
});
