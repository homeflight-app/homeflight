// Every screen in the seven languages and the pseudo-language, at 360×560 and 200 % text.
import { expect, test, type Page } from '@playwright/test';
import { readdirSync, readFileSync } from 'node:fs';
import { badText, holdPairing, markOff, startWithoutDestinations } from './helpers';

const DIR = new URL('../../../i18n/', import.meta.url);
const read = (code: string): Record<string, string> =>
  JSON.parse(readFileSync(new URL(`${code}.json`, DIR), 'utf-8'));
// The pseudo-language as `lib/i18n` makes it.
const pseudo = Object.fromEntries(
  Object.entries(read('en')).map(([key, text]) => [
    key,
    `[!! ${text.replace(/[aeiouAEIOU]/g, (vowel) => vowel + vowel)} !!]`,
  ]),
);
const CODES = readdirSync(DIR)
  .filter((name) => /^[a-z]{2}\.json$/.test(name))
  .map((name) => name.slice(0, 2));

type Screens = {
  t: (key: string, name?: string) => string;
  look: (screen: string) => Promise<void>;
  click: (key: string, name?: string) => Promise<void>;
  press: (name: string) => Promise<void>;
  see: (key: string, name?: string) => Promise<void>;
};

/** Loads the app once in `code`, lets `walk` visit its screens and reports them all at once. */
async function visit(page: Page, code: string, walk: (s: Screens) => Promise<void>) {
  const texts = code === 'xx' ? pseudo : read(code);
  const t = (key: string, name = '') => texts[key]!.replace('{name}', name);
  const bad: string[] = [];
  await page.clock.setFixedTime(new Date('2030-01-15T10:00:00'));
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.addInitScript((chosen) => localStorage.setItem('hf.language', chosen), code);
  await holdPairing(page);
  await page.goto('/');
  const press = (name: string) => page.getByRole('button', { name }).first().click();
  // A button's name starts with its text, or ends with it after a comma: "Neu" is not "Erneut".
  const named = (text: string) =>
    new RegExp(`(^|, )${text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&').replace(/\s+/g, '\\s+')}`);
  await walk({
    t,
    press,
    click: (key, name) =>
      page
        .getByRole('button', { name: named(t(key, name)) })
        .first()
        .click(),
    see: (key, name) =>
      expect(page.getByRole('heading', { name: t(key, name) }).first()).toBeVisible(),
    look: async (screen) => {
      await page.waitForTimeout(100);
      // The pseudo-language's doubled vowels make words nobody has to read whole.
      for (const what of await badText(page, code !== 'xx')) bad.push(`${screen}: ${what}`);
    },
  });
  expect(bad).toEqual([]);
}

test.beforeEach(({}, info) => {
  test.skip(info.project.name !== 'font-200', 'large text only');
});

for (const code of [...CODES, 'xx']) {
  test(`${code}: home, sending, people and settings`, async ({ page, context }) => {
    await context.grantPermissions(['clipboard-read', 'clipboard-write']);
    await visit(page, code, async ({ t, look, click, press, see }) => {
      await expect(page.getByRole('button', { name: 'My phone' })).toBeVisible();
      await look('home');
      await press('My phone');
      await see('home.ready');
      await look('delivered');
      await markOff(page, 'My phone');
      await press('My phone');
      await see('home.off', 'My phone');
      await look('waiting');
      // With it still waiting, the failure would be one row of two.
      await click('common.cancel');
      await page.evaluate(() => window.__fake.failNext());
      await press('Living room PC');
      await see('fail.other', 'Living room PC');
      await look('failed');
      // Put away: with it there, what comes next would be rows and not alone.
      await click('fail.dismiss');

      await click('home.add');
      await look('add');
      await click('add.whose_mine');
      await look('add, which');
      await click('add.phone');
      await expect(page.getByText('123 456 789')).toBeVisible();
      await look('add, code');
      await click('add.type_numbers');
      await look('join by numbers');
      await click('common.back');
      await click('common.back');
      await click('invite.them');
      await look('paste');
      await click('common.back');
      await click('add.whose_other');
      await page.getByRole('textbox').fill('Ana');
      await look('invite, name');
      await click('common.continue');
      await look('invite, way');
      await click('invite.here');
      await expect(page.getByText('123 456 789')).toBeVisible();
      await look('invite, here');
      await click('common.back');
      await click('invite.send');
      await look('invite, link');
      await click('invite.copy');
      await look('invite, copied');
      await click('common.done');
      await look('home, invitation open');
      await page.evaluate(async () => {
        const [open] = await window.__fake.invitations();
        window.__fake.opened(open!.id);
      });
      await see('confirm.ask_person', 'Ana');
      await look('confirm a person');
      await click('confirm.yes');

      await press('Ana');
      await look('holding');
      await page.keyboard.press('Escape');
      await page.evaluate(() => window.__fake.firstSend(['beach.jpg']));
      await expect(page.getByRole('dialog')).toBeVisible();
      await look('first send');
      await page.keyboard.press('Escape');
      await look('first send, waiting');
      await click('first.answer');
      await click('first.accept');
      await page.evaluate(() => window.__fake.endedBy('Bea'));
      await expect(page.getByText(t('plan.blocked_revoked', 'Bea'))).toBeVisible();
      await look('home, ended');

      await click('settings.title');
      await look('settings');
      await press('Ana');
      await click('settings.remove_person');
      await look('remove a person');
      await page.keyboard.press('Escape');
      await click('common.back');
      await press('My phone');
      await look('destination');
      await click('settings.remove_device');
      await look('remove a destination');
      await page.keyboard.press('Escape');
      await click('common.back');
      await press('/home/me/Pictures');
      await look('folder');
      // Exactly: "Remove Bea", above, starts the same.
      await page.getByRole('button', { name: t('settings.remove_this'), exact: true }).click();
      await look('remove a folder');
      await page.keyboard.press('Escape');
      await page.keyboard.press('Escape');
      await click('settings.advanced');
      await look('advanced');
      await click('relay.title');
      await page.getByRole('radio').last().check();
      await look('relay');
      await click('common.back');
      await click('settings.quit');
      await look('quit');
    });
  });

  test(`${code}: nothing can be saved`, async ({ page }) => {
    await page.addInitScript(() => {
      Object.defineProperty(window, '__fake', {
        configurable: true,
        set(value) {
          Object.defineProperty(window, '__fake', { value, configurable: true, writable: true });
          value.inboxRefused = () => Promise.resolve(true);
        },
      });
    });
    await visit(page, code, async ({ t, look }) => {
      await expect(page.getByText(t('home.downloads_refused'))).toBeVisible();
      await look('home, refused');
    });
  });

  test(`${code}: the first start`, async ({ page }) => {
    await startWithoutDestinations(page);
    await visit(page, code, async ({ look, click, see }) => {
      await look('first home');
      await page.evaluate(() => window.__fake.sendToApp(['/a/a.jpg', '/a/b.jpg']));
      await see('home.first_files');
      await look('first home, photos wait');
      await click('settings.title');
      await click('relay.title');
      await look('first home, settings');
      await click('common.done');
      await click('home.add');
      await look('first add');
      await click('add.whose_mine');
      await expect(page.locator('.qr svg')).toBeVisible();
      await look('first code');
      await page.evaluate(() => (window as unknown as { __answer: () => void }).__answer());
      await see('confirm.ask', 'Kitchen PC');
      await look('confirm');
      await click('confirm.yes');
      await expect(page.locator('.qr')).toHaveCount(0);
      await look('paired');
    });
  });

  for (const [why, platform] of [
    ['noKeyring', 'Linux x86_64'],
    ['keyringLocked', 'Linux x86_64'],
    ['keyringLocked', 'MacIntel'],
    ['keyringLocked', 'Win32'],
  ] as const)
    test(`${code}: ${why} on ${platform}`, async ({ page }) => {
      await page.addInitScript(
        ([why, platform]) => {
          Object.defineProperty(navigator, 'platform', { value: platform });
          Object.defineProperty(window, '__fake', {
            configurable: true,
            set(value) {
              Object.defineProperty(window, '__fake', {
                value,
                configurable: true,
                writable: true,
              });
              value.device = () => Promise.reject({ code: why });
            },
          });
        },
        [why, platform],
      );
      await visit(page, code, async ({ t, look }) => {
        await expect(page.getByRole('button', { name: t('nokeyring.retry') })).toBeVisible();
        await look('no keyring');
      });
    });
}
