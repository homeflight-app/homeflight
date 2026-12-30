import { expect, test, type Page } from '@playwright/test';
import { expectLayout, holdPairing } from './helpers';

async function toWay(page: Page) {
  await page.goto('/');
  await page.getByRole('button', { name: 'Add' }).click();
  await page.getByRole('button', { name: /^Someone else’s/ }).click();
  const name = page.getByRole('textbox', { name: 'Name of their device' });
  await expect(name).toBeFocused();
  await name.fill('Ana');
  await expectLayout(page);
  await name.press('Enter');
  await expect(page.getByRole('heading', { name: 'How do you add it?' })).toBeVisible();
  await expectLayout(page);
}

test('invite a person: a link, waiting, their pictures', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write']);
  await toWay(page);
  await page.getByRole('button', { name: /Send a link/ }).click();
  await expect(page.getByText(/homeflight\.app/)).toBeVisible();
  await expect(page.getByRole('button', { name: 'Copy link' })).toBeFocused();
  await expectLayout(page);
  await page.getByRole('button', { name: 'Copy link' }).click();
  await expect(page.getByRole('button', { name: 'Done' })).toBeFocused();
  await expectLayout(page);
  await page.getByRole('button', { name: 'Done' }).click();
  await expect(
    page.getByRole('heading', { name: 'Waiting for the invitation for Ana to be opened' }),
  ).toBeVisible();
  await page.evaluate(async () => {
    const [open] = await window.__fake.invitations();
    window.__fake.opened(open.id);
  });
  await expect(page.getByRole('heading', { name: 'Does Ana show these pictures?' })).toBeVisible();
  await expectLayout(page);
  await page.getByRole('button', { name: 'Yes, the same' }).click();
  await expect(page.getByRole('button', { name: 'Send to Ana', exact: true })).toBeVisible();
});

/** A field of another page, with `text` selected: the app takes the pastes of its own. */
async function fieldWith(page: Page, text: string) {
  const other = await page.context().newPage();
  await other.setContent('<textarea></textarea>');
  const field = other.locator('textarea');
  await field.fill(text);
  await field.selectText();
  return field;
}

/** What a paste gives, with a real key: no permission is needed, and every engine does it. */
async function pasted(page: Page): Promise<string> {
  const field = await fieldWith(page, '');
  await field.press('Control+V');
  await expect(field).not.toHaveValue('');
  const text = await field.inputValue();
  await field.page().close();
  return text;
}

/** Leaves `before` in the clipboard, so that a copy that fails shows. */
async function copyBefore(page: Page): Promise<void> {
  const field = await fieldWith(page, 'before');
  await field.press('Control+C');
  await field.page().close();
}

// The system's clipboard of a real browser: a double says nothing of when the text gets there.
for (const how of ['the message', 'all the page', 'a word']) {
  test(`copying ${how} by hand`, async ({ page }) => {
    await toWay(page);
    await copyBefore(page);
    await page.getByRole('button', { name: /Send a link/ }).click();
    const message = page.getByText(/homeflight\.app/);
    await expect(message).toBeVisible();
    const whole = (await message.textContent())!;
    if (how === 'the message') await message.click({ clickCount: 3 });
    else if (how === 'all the page') await page.keyboard.press('Control+A');
    else await message.dblclick({ position: { x: 24, y: 24 } });
    await page.keyboard.press('Control+C');
    const done = page.getByRole('button', { name: 'Done' });
    if (how === 'a word') {
      await expect(done).toBeHidden();
      const word = (await pasted(page)).trim();
      expect(word).not.toBe('before');
      expect(whole).toContain(word);
      return;
    }
    await expect(done).toBeFocused();
    expect((await pasted(page)).trim()).toBe(whole);
    await page.getByRole('button', { name: 'Back' }).click();
    await expect(
      page.getByRole('heading', { name: 'Waiting for the invitation for Ana to be opened' }),
    ).toBeVisible();
    expect(await page.evaluate(() => window.__fake.invitations())).toHaveLength(1);
  });
}

test('invite a person who is here, or on the phone', async ({ page }) => {
  // The fake's other side would answer in 300 ms: the code is looked at first.
  await holdPairing(page);
  await toWay(page);
  await page.getByRole('button', { name: /Give them a code/ }).click();
  await expect(page.getByRole('img', { name: 'Code for Ana' })).toBeVisible();
  await expect(page.getByText('123 456 789')).toBeVisible();
  await expectLayout(page);
});
