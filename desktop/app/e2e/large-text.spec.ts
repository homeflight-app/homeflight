// German has the longest words: at 360 px and 200 % text none is cut or broken inside.
import { expect, test, type Page } from '@playwright/test';
import { existsSync, readFileSync } from 'node:fs';
import { badText, holdPairing, markOff, startWithoutDestinations } from './helpers';

const file = new URL('../../../i18n/de.json', import.meta.url);
const texts: Record<string, string> = existsSync(file)
  ? JSON.parse(readFileSync(file, 'utf-8'))
  : {};
const t = (key: string) => texts[key]!;

test.use({ locale: 'de' });

test.beforeEach(async ({ page }, info) => {
  test.skip(!existsSync(file), 'no de.json yet');
  test.skip(info.project.name !== 'font-200', 'large text only');
  await page.clock.setFixedTime(new Date('2030-01-15T10:00:00'));
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await holdPairing(page);
});

const button = (page: Page, name: string) => page.getByRole('button', { name }).first();

async function look(page: Page, what: string): Promise<void> {
  await page.waitForTimeout(250);
  expect.soft(await badText(page, true), what).toEqual([]);
}

test('first home', async ({ page }) => {
  await startWithoutDestinations(page);
  await page.goto('/');
  await expect(button(page, t('invite.them'))).toBeVisible();
  await look(page, 'first home');
  await page.evaluate(() => window.__fake.sendToApp(['/a/a.jpg', '/a/b.jpg']));
  await expect(page.getByRole('heading', { name: t('home.first_files') })).toBeVisible();
  await look(page, 'first home, photos wait');
  await button(page, t('settings.title')).click();
  await button(page, t('relay.title')).click();
  await look(page, 'first home, settings');
  await button(page, t('common.done')).click();
  await button(page, t('home.add')).click();
  await look(page, 'first add');
  await button(page, t('add.whose_mine')).click();
  await expect(page.locator('.qr svg')).toBeVisible();
  await look(page, 'code');
  await button(page, t('add.type_numbers')).click();
  await look(page, 'numbers');
  await button(page, t('common.back')).click();
  await button(page, t('add.whose_mine')).click();
  await page.evaluate(() => (window as unknown as { __answer: () => void }).__answer());
  await expect(button(page, t('confirm.yes'))).toBeVisible();
  await look(page, 'confirm');
});

test('send', async ({ page }) => {
  await page.goto('/');
  await expect(button(page, 'My phone')).toBeVisible();
  await look(page, 'home');
  await button(page, 'My phone').click();
  await expect(page.getByRole('heading', { name: t('home.ready') })).toBeVisible();
  await look(page, 'delivered');
  await markOff(page, 'My phone');
  await button(page, 'My phone').click();
  await page.waitForTimeout(6000);
  await look(page, 'waiting');
  // With it still waiting, the failure would be one row of two.
  await button(page, t('common.cancel')).click();
  await page.evaluate(() => window.__fake.failNext());
  await button(page, 'Living room PC').click();
  await expect(button(page, t('fail.retry'))).toBeVisible();
  await look(page, 'failed');
});

test('person', async ({ page }) => {
  await page.goto('/');
  await button(page, t('home.add')).click();
  await look(page, 'add');
  await button(page, t('add.whose_other')).click();
  await page.getByRole('textbox').fill('Ana');
  await look(page, 'invite');
  await page.getByRole('textbox').press('Enter');
  await look(page, 'invite-way');
  await button(page, t('invite.here')).click();
  await expect(page.getByText('123 456 789')).toBeVisible();
  await look(page, 'invite-here');
  await button(page, t('common.back')).click();
  await button(page, t('invite.send')).click();
  await look(page, 'invite-link');
});

test('first send', async ({ page }) => {
  await page.goto('/');
  await expect(button(page, 'My phone')).toBeVisible();
  await page.evaluate(() => window.__fake.firstSend(['beach.jpg']));
  await expect(page.getByRole('dialog')).toBeVisible();
  await look(page, 'dialog');
});

test('settings', async ({ page }) => {
  await page.goto('/');
  await button(page, t('settings.title')).click();
  await look(page, 'settings');
  await button(page, 'My phone').click();
  await look(page, 'destination');
  await button(page, t('settings.remove_device')).click();
  await look(page, 'remove');
  await page.keyboard.press('Escape');
  await button(page, t('common.back')).click();
  await button(page, t('settings.advanced')).click();
  await look(page, 'advanced');
  await button(page, t('relay.title')).click();
  await page.getByRole('radio').last().check();
  await look(page, 'relay');
  await button(page, t('common.back')).click();
  await button(page, t('settings.quit')).click();
  await look(page, 'quit');
});
