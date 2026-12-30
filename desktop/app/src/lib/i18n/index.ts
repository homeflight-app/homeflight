import { createSubscriber } from 'svelte/reactivity';
import type { Phrase } from '../api/types';
import { dateTime, time } from './format';

const files = import.meta.glob<Record<string, string>>('$i18n/*.json', {
  eager: true,
  import: 'default',
});

const shipped: Record<string, Record<string, string>> = {};
for (const [path, catalogue] of Object.entries(files)) {
  const code = path.match(/([a-z]{2})\.json$/)?.[1];
  if (code) shipped[code] = catalogue;
}

export interface Language {
  code: string;
  name: string;
}

export const languages: Language[] = Object.entries(shipped).map(([code, texts]) => ({
  code,
  name: texts['lang.name'] ?? code,
}));

function pseudoText(text: string): string {
  return `[!! ${text.replace(/[aeiouAEIOU]/g, (vowel) => vowel + vowel)} !!]`;
}

function pseudoCatalogue(): Record<string, string> {
  const english = shipped.en ?? {};
  return Object.fromEntries(Object.entries(english).map(([key, text]) => [key, pseudoText(text)]));
}

let active: Record<string, string> = shipped.en ?? {};
let locale = 'en';
let notify: (() => void) | null = null;

const track = createSubscriber((update) => {
  notify = update;
  return () => {
    notify = null;
  };
});

// Plain "pt" formats and counts as Brazil does.
const LOCALES: Record<string, string> = { pt: 'pt-PT' };

function localeOf(code: string): string {
  return LOCALES[code] ?? code;
}

function resolve(code: string): { texts: Record<string, string>; locale: string } {
  if (code === 'system') {
    const preferred =
      typeof navigator === 'undefined' ? [] : (navigator.languages ?? [navigator.language]);
    for (const tag of preferred) {
      const two = tag.slice(0, 2).toLowerCase();
      if (shipped[two]) return { texts: shipped[two], locale: localeOf(two) };
    }
    return { texts: shipped.en ?? {}, locale: 'en' };
  }
  if (code === 'xx') return { texts: pseudoCatalogue(), locale: 'en' };
  if (shipped[code]) return { texts: shipped[code], locale: localeOf(code) };
  return { texts: shipped.en ?? {}, locale: 'en' };
}

export function setLanguage(code: string | 'system'): void {
  const next = resolve(code);
  const changed = active !== next.texts || locale !== next.locale;
  active = next.texts;
  locale = next.locale;
  // A screen reader takes its voice from here.
  if (typeof document !== 'undefined') document.documentElement.lang = locale;
  if (changed) notify?.();
}

const CHOSEN_KEY = 'hf.language';

/** The language chosen by hand in Settings, or `system`. */
export function chosenLanguage(): string {
  return localStorage.getItem(CHOSEN_KEY) ?? 'system';
}

/** A choice by hand: it wins over the system's language from now on. */
export function chooseLanguage(code: string): void {
  localStorage.setItem(CHOSEN_KEY, code);
  setLanguage(code);
  // Also when the texts stay the same: whether it was chosen by hand has changed.
  notify?.();
}

export function currentLocale(): string {
  track();
  return locale;
}

const missing = new Set<string>();

export function t(key: string, params: Record<string, string | number> = {}): string {
  track();
  const template = active[key];
  if (template === undefined) {
    if (!missing.has(key)) {
      missing.add(key);
      console.warn(`i18n: missing key ${key}`);
    }
    return key;
  }
  return template.replace(/\{([^{}]+)\}/g, (whole, name: string) => {
    const value = params[name];
    return value === undefined ? whole : String(value);
  });
}

export function tn(
  key: string,
  count: number,
  params: Record<string, string | number> = {},
): string {
  // French counts 0 as one; the catalogues have only these two forms.
  const one = new Intl.PluralRules(currentLocale()).select(count) === 'one';
  return t(`${key}.${one ? 'one' : 'other'}`, { count, ...params });
}

export function phrase(p: Phrase): string {
  const params: Record<string, string> = {};
  for (const [name, value] of p.params) {
    if (name === 'date') params[name] = dateTime(Number(value));
    else if (name === 'time') params[name] = time(Number(value));
    else params[name] = value;
  }
  return t(p.key, params);
}

setLanguage(chosenLanguage());
