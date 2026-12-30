import { expect, type Page } from '@playwright/test';
import type { FakeApi } from '../src/lib/api/fake';

declare global {
  interface Window {
    __fake: FakeApi;
  }
}

// The destinations the fake starts with (`src/lib/api/fake.ts`).
const INITIAL_DESTINATIONS = ['0123456789abcdef/0011223344556677', 'fedcba9876543210'];

/** Empties the fake's destinations before the app starts, for the first-run flow. */
export async function startWithoutDestinations(page: Page): Promise<void> {
  await page.addInitScript((ids: string[]) => {
    Object.defineProperty(window, '__fake', {
      configurable: true,
      set(value: FakeApi) {
        Object.defineProperty(window, '__fake', { value, configurable: true, writable: true });
        for (const id of ids) void value.removeDestination(id);
      },
    });
  }, INITIAL_DESTINATIONS);
}

/** Marks the destination the fake knows by `name` as off. */
export async function markOff(page: Page, name: string): Promise<void> {
  await page.evaluate(async (destinationName) => {
    const fake = window.__fake;
    const destination = (await fake.destinations()).find((item) => item.name === destinationName);
    if (!destination) throw new Error(`no destination called ${destinationName}`);
    fake.offline(destination.id);
  }, name);
}

/** No horizontal scroll bar and no button whose text is wider than the button. */
export async function expectLayout(page: Page): Promise<void> {
  const report = await page.evaluate(() => {
    const root = document.documentElement;
    const clipped = [...document.querySelectorAll('button')]
      .filter((button) => {
        const box = button.getBoundingClientRect();
        return box.width > 0 && button.scrollWidth > button.clientWidth;
      })
      .map((button) => ({
        text: (button.textContent ?? '').trim(),
        scrollWidth: button.scrollWidth,
        clientWidth: button.clientWidth,
      }));
    const zeroWidth = [...document.querySelectorAll('body *')]
      .filter((element) => {
        const text = [...element.childNodes]
          .filter((node) => node.nodeType === Node.TEXT_NODE)
          .map((node) => node.textContent ?? '')
          .join('')
          .trim();
        if (text.length === 0) return false;
        const style = getComputedStyle(element);
        const box = element.getBoundingClientRect();
        return (
          style.display !== 'none' &&
          style.visibility !== 'hidden' &&
          box.height > 0 &&
          box.width === 0
        );
      })
      .map((element) => (element.textContent ?? '').trim());
    return {
      horizontalScroll: root.scrollWidth > root.clientWidth,
      clipped,
      zeroWidth,
    };
  });
  expect.soft(report.horizontalScroll, 'horizontal scroll bar').toBe(false);
  expect.soft(report.clipped, 'buttons with clipped text').toEqual([]);
  expect.soft(report.zeroWidth, 'text elements with width 0').toEqual([]);
}

/** The fake's other device waits for `window.__answer()`, not 300 ms. */
export async function holdPairing(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const real = window.setTimeout.bind(window);
    const held: (() => void)[] = [];
    window.setTimeout = ((fire: () => void, ms?: number) => {
      if (ms !== 300) return real(fire, ms);
      held.push(fire);
      return 0;
    }) as typeof window.setTimeout;
    // In order: of two doors the drawing answers first, and the other is cancelled then.
    Object.assign(window, { __answer: () => held.splice(0).forEach((fire) => fire()) });
  });
}

/**
 * What is wrong with the texts on screen: a clipped button, a sideways scroll, a raw key, a text
 * shortened with dots and, with `wholeWords`, a word broken inside.
 */
export async function badText(page: Page, wholeWords: boolean): Promise<string[]> {
  return page.evaluate((words) => {
    const found: string[] = [];
    const key = /^[a-z]+\.[a-z0-9_.]+$/;
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const parent = node.parentElement!;
      const text = node.textContent!.trim();
      if (!text || parent.getBoundingClientRect().width <= 1) continue;
      // A file's name looks like a key.
      if (key.test(text) && !/\.(jpg|png)$/.test(text)) found.push(`key: ${text}`);
      for (const match of words ? node.textContent!.matchAll(/\S+/g) : []) {
        // Addresses and paths may break anywhere; "gnome-keyring" may break at its hyphen.
        if (/[/\\-]|\w\.\w/.test(match[0])) continue;
        const range = document.createRange();
        range.setStart(node, match.index);
        range.setEnd(node, match.index + match[0].length);
        const tops = [...range.getClientRects()].map((box) => Math.round(box.top));
        if (new Set(tops).size > 1) found.push(`broken: ${match[0]}`);
      }
      const style = getComputedStyle(parent);
      const cuts = style.textOverflow === 'ellipsis' || style.webkitLineClamp !== 'none';
      const over =
        parent.scrollWidth > parent.clientWidth || parent.scrollHeight > parent.clientHeight + 1;
      if (cuts && over) found.push(`cut: ${text}`);
    }
    for (const button of document.querySelectorAll('button')) {
      const box = button.getBoundingClientRect();
      if (box.width > 0 && button.scrollWidth > button.clientWidth) {
        found.push(`clipped button: ${button.textContent!.trim()}`);
      }
      const name = button.getAttribute('aria-label') ?? '';
      if (key.test(name)) found.push(`key: ${name}`);
    }
    if (document.documentElement.scrollWidth > innerWidth) found.push('horizontal scroll');
    return found;
  }, wholeWords);
}
