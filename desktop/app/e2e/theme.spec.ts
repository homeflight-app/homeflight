// The theme of Settings, against the opposite appearance of the system.
import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';

const PAPER = {
  light: 'rgb(255, 255, 255)',
  dark: 'rgb(17, 18, 20)',
  night: 'rgb(11, 18, 36)',
};

async function shows(page: Page, theme: keyof typeof PAPER): Promise<void> {
  await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
  await expect(page.locator('body')).toHaveCSS('background-color', PAPER[theme]);
}

async function contrast(page: Page): Promise<void> {
  const { violations } = await new AxeBuilder({ page }).withRules(['color-contrast']).analyze();
  expect.soft(violations.flatMap((v) => v.nodes.map((n) => n.target))).toEqual([]);
}

async function choose(page: Page, value: string): Promise<void> {
  await page.getByRole('button', { name: 'Settings' }).click();
  await page.getByRole('combobox', { name: 'Theme' }).selectOption(value);
}

for (const [system, chosen] of [
  ['dark', 'light'],
  ['light', 'dark'],
  ['dark', 'night'],
] as const) {
  test(`${chosen} chosen on a ${system} system, also after a restart`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: system, reducedMotion: 'reduce' });
    await page.goto('/');
    await shows(page, system);
    await choose(page, chosen);
    await shows(page, chosen);
    await contrast(page);

    // Without the app's own code: the first frame has it already.
    await page.route('**/assets/*.js', (route) => route.abort());
    await page.reload();
    await shows(page, chosen);
    await page.unroute('**/assets/*.js');
    await page.reload();
    await expect(page.getByRole('button', { name: 'My phone' })).toBeVisible();
    await shows(page, chosen);
    await contrast(page);

    await choose(page, 'system');
    await shows(page, system);
    // Automatic never takes midnight blue.
    const other = chosen === 'light' ? 'light' : 'dark';
    await page.emulateMedia({ colorScheme: other });
    await shows(page, other);
  });
}

test('the scroll bars are thin, in the colours of the theme, and only where something scrolls', async ({
  page,
}) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings' }).click();
  // A little over half way from `--hf-page` to `--hf-edge` of each theme.
  const LIGHT = /^color\(srgb 0\.692\d* 0\.721\d* 0\.780\d*\) rgba\(0, 0, 0, 0\)$/;
  const DARK = /^color\(srgb 0\.334\d* 0\.346\d* 0\.369\d*\) rgba\(0, 0, 0, 0\)$/;
  const bars = () =>
    page.locator('.screen main').evaluate((box) => {
      const { scrollbarWidth, scrollbarColor } = getComputedStyle(box);
      return { scrollbarWidth, scrollbarColor };
    });
  await page.emulateMedia({ colorScheme: 'light' });
  expect((await bars()).scrollbarWidth).toBe('thin');
  expect((await bars()).scrollbarColor).toMatch(LIGHT);
  await page.emulateMedia({ colorScheme: 'dark' });
  await expect.poll(async () => (await bars()).scrollbarColor).toMatch(DARK);
  // A page that fits has none.
  await page.setViewportSize({ width: 1000, height: 1600 });
  expect(await page.evaluate(() => innerWidth - document.documentElement.clientWidth)).toBe(0);
});
