import { expect, test, type Page } from '@playwright/test';
import { holdPairing, startWithoutDestinations } from './helpers';

// The window at 150 % and 200 % zoom: 320 and 240 px of page.
for (const width of [320, 240]) {
  test(`the ring of the gear is whole at ${width} px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 560 });
    await page.goto('/');
    const gear = page.getByRole('button', { name: 'Settings' });
    await expect(gear).toBeVisible();
    await page.keyboard.press('Tab');
    await expect(gear).toBeFocused();
    const over = await gear.evaluate((button) => {
      const style = getComputedStyle(button);
      const ring = parseFloat(style.outlineWidth) + parseFloat(style.outlineOffset);
      return button.getBoundingClientRect().right + ring - document.documentElement.clientWidth;
    });
    expect(over).toBeLessThanOrEqual(0);
  });
}

for (const width of [360, 480, 900]) {
  test(`"Clear history" is a capsule in the middle at ${width} px, its ring whole`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height: 560 });
    await page.goto('/');
    await page.evaluate(() => window.__fake.receive(['a.pdf']));
    const clear = page.getByRole('button', { name: 'Clear history' });
    await expect(clear).toBeVisible();
    await page.getByRole('button', { name: /a\.pdf/ }).focus();
    await page.keyboard.press('Tab');
    await expect(clear).toBeFocused();
    const { ring, middle, list, gap, high, rem } = await clear.evaluate((button) => {
      const style = getComputedStyle(button);
      const box = button.getBoundingClientRect();
      const row = document.querySelector('section .item')!.getBoundingClientRect();
      return {
        ring: box.left - parseFloat(style.outlineWidth) - parseFloat(style.outlineOffset),
        middle: box.left + box.width / 2,
        list: row.left + row.width / 2,
        gap: box.top - row.bottom,
        high: box.height,
        rem: parseFloat(getComputedStyle(document.documentElement).fontSize),
      };
    });
    expect(ring).toBeGreaterThanOrEqual(0);
    expect(Math.abs(middle - list)).toBeLessThanOrEqual(1);
    expect(gap).toBeCloseTo(1.5 * rem, 0);
    expect(high).toBeCloseTo(2 * rem, 0);
  });
}

/** Gives the focus to every control on the page and says whose ring the window or a box cuts. */
async function cutRings(page: Page): Promise<{ seen: number; cut: string[] }> {
  // The last input was a key: every focus from here on shows its ring.
  await page.keyboard.press('Tab');
  return page.evaluate(() => {
    const root = document.documentElement;
    const top = document.querySelector('dialog:modal') ?? document;
    const cut: string[] = [];
    let seen = 0;
    for (const node of top.querySelectorAll<HTMLElement>('button, a[href], input, select')) {
      node.focus();
      if (document.activeElement !== node) continue;
      // A field or a choice may show the ring on the box around it.
      let ringed: HTMLElement | null = node;
      while (ringed && getComputedStyle(ringed).outlineStyle === 'none') {
        ringed = ringed.parentElement;
      }
      const name = node.getAttribute('aria-label') ?? (node.textContent!.trim() || node.outerHTML);
      if (!ringed) {
        cut.push(`${name}: no ring`);
        continue;
      }
      seen += 1;
      const style = getComputedStyle(ringed);
      const ring = parseFloat(style.outlineWidth) + parseFloat(style.outlineOffset);
      const box = ringed.getBoundingClientRect();
      const over = (left: number, right: number) =>
        Math.max(left - (box.left - ring), box.right + ring - right);
      let most = over(0, root.clientWidth);
      most = Math.max(most, ring - box.top - scrollY);
      for (let up = ringed.parentElement; up && up !== root; up = up.parentElement) {
        if (getComputedStyle(up).overflowX === 'visible') continue;
        const clip = up.getBoundingClientRect();
        most = Math.max(most, over(clip.left, clip.right));
      }
      if (most > 0.5) cut.push(`${name}: ${most.toFixed(1)} px`);
    }
    return { seen, cut };
  });
}

test('no focus ring is cut on Home, in Settings or while pairing', async ({ page }) => {
  await holdPairing(page);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const click = (name: string | RegExp) =>
    page
      .getByRole('button', { name, exact: typeof name === 'string' })
      .first()
      .click();
  const whole = async (what: string) => {
    const { seen, cut } = await cutRings(page);
    expect.soft(seen, what).toBeGreaterThan(0);
    expect.soft(cut, what).toEqual([]);
  };

  await page.goto('/');
  await page.evaluate(async () => {
    const fake = window.__fake;
    fake.receive(['a.pdf']);
    fake.failNext();
    await fake.sendFiles((await fake.destinations())[0]!.id, ['/a/b.pdf']);
  });
  await expect(page.getByRole('button', { name: 'Dismiss' })).toBeVisible();
  await whole('Home, one that failed');
  await click('Clear history');
  await whole('the question');
  await click('Cancel');
  await page.evaluate(async () => {
    const fake = window.__fake;
    const to = (await fake.destinations())[1]!.id;
    fake.offline(to);
    for (let i = 0; i < 6; i += 1) await fake.sendFiles(to, [`/a/${i}.pdf`]);
  });
  await expect(page.locator('.more button')).toBeVisible();
  await whole('Home, many that wait');

  await click('Settings');
  await whole('Settings');
  await click(/^Name /);
  await whole('Settings, the name');
  await page.keyboard.press('Escape');
  await page.goto('/');
  await click('Settings');
  await click(/^My phone/);
  await whole('Settings, a device');
  await click('Back');
  await click(/^Advanced/);
  await whole('Advanced');

  await page.goto('/');
  await click('Add');
  await whole('Add');
  await click(/^Mine/);
  await whole('which device');
  await click('A phone or a tablet');
  await expect(page.locator('.qr svg')).toBeVisible();
  await whole('the code');
  await click('Type the other device’s numbers');
  await whole('the numbers');
  await click('Back');
  await click('A phone or a tablet');
  await page.evaluate(() => (window as unknown as { __answer: () => void }).__answer());
  await expect(page.getByRole('button', { name: 'Yes, the same' })).toBeVisible();
  await expect(page.locator('.pin[inert], .buttons[inert]')).toHaveCount(0);
  await whole('the pictures');
});

test('no focus ring is cut on the first Home nor in its Settings', async ({ page }) => {
  await startWithoutDestinations(page);
  await page.goto('/');
  await expect(page.getByRole('button', { name: 'I have been invited' })).toBeVisible();
  expect((await cutRings(page)).cut).toEqual([]);
  await page.getByRole('button', { name: 'Settings' }).click();
  await page.getByRole('button', { name: /^Relay/ }).click();
  await page.getByRole('radio', { name: /^Another relay/ }).check();
  const { seen, cut } = await cutRings(page);
  expect(seen).toBeGreaterThan(6);
  expect(cut).toEqual([]);
});
