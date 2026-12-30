import { afterEach, describe, expect, it, vi } from 'vitest';
import { bytes, dateTime, time } from './format';
import { chooseLanguage, chosenLanguage, languages, phrase, setLanguage, t, tn } from './index';

afterEach(() => {
  setLanguage('en');
  vi.restoreAllMocks();
});

describe('i18n', () => {
  it('t_replaces_params', () => {
    setLanguage('en');
    expect(t('plan.when_tapped', { name: 'Ana' })).toBe(
      'It will arrive when Ana taps the notification',
    );
    setLanguage('es');
    expect(t('plan.when_tapped', { name: 'Ana' })).toBe('Llegará cuando Ana toque la notificación');
  });

  it('tn_picks_one_and_other', () => {
    setLanguage('en');
    expect(tn('thing.files', 1)).toBe('1 file');
    expect(tn('thing.files', 3)).toBe('3 files');
  });

  it('portuguese_is_the_one_of_portugal', () => {
    setLanguage('pt');
    expect(tn('thing.files', 0)).toBe('0 ficheiros');
  });

  it('a_choice_by_hand_is_remembered', () => {
    chooseLanguage('es');
    expect(chosenLanguage()).toBe('es');
    expect(t('common.cancel')).toBe('Cancelar');
    localStorage.clear();
  });

  it('the_document_says_the_language_of_the_app', () => {
    // A screen reader reads with the voice of this.
    for (const [code, lang] of [
      ['es', 'es'],
      ['gl', 'gl'],
      ['it', 'it'],
      ['pt', 'pt-PT'],
      ['en', 'en'],
    ] as const) {
      setLanguage(code);
      expect(document.documentElement.lang).toBe(lang);
    }
    chooseLanguage('fr');
    expect(document.documentElement.lang).toBe('fr');
    chooseLanguage('de');
    expect(document.documentElement.lang).toBe('de');
    localStorage.clear();
  });

  it('a_missing_key_shows_the_key', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    expect(t('no.such_key')).toBe('no.such_key');
    expect(t('no.such_key')).toBe('no.such_key');
    expect(warn).toHaveBeenCalledOnce();
  });

  it('system_language_falls_back_to_english', () => {
    setLanguage('es');
    const original = Object.getOwnPropertyDescriptor(navigator, 'languages');
    Object.defineProperty(navigator, 'languages', { value: ['zz-ZZ'], configurable: true });
    try {
      setLanguage('system');
      expect(t('common.cancel')).toBe('Cancel');
    } finally {
      if (original) Object.defineProperty(navigator, 'languages', original);
    }
  });

  it('phrase_formats_a_date_param', () => {
    setLanguage('en');
    const unix = Date.UTC(2030, 0, 15, 18, 42) / 1000;
    const formatted = new Intl.DateTimeFormat('en', {
      year: 'numeric',
      month: 'long',
      day: 'numeric',
    }).format(new Date(unix * 1000));
    expect(
      phrase({
        key: 'plan.deadline',
        params: [
          ['name', 'Ana'],
          ['date', String(unix)],
        ],
      }),
    ).toBe(`If Ana does not receive it before ${formatted}, it will have to be sent again`);
  });

  it('formats_time_and_bytes_in_the_current_language', () => {
    setLanguage('en');
    expect(time(Date.UTC(2030, 0, 15, 18, 42) / 1000)).toMatch(/\d{2}:\d{2}/);
    expect(t('common.cancel')).toBe('Cancel');
    expect(dateTime(Date.now() / 1000)).toMatch(/\d{2}:\d{2}/);
    expect(bytes(12_000_000)).toBe('12 MB');
    setLanguage('es');
    expect(t('common.cancel')).toBe('Cancelar');
    expect(bytes(12_000_000)).toBe('12 MB');
  });

  it('languages_use_their_own_names', () => {
    expect(languages).toEqual(
      expect.arrayContaining([
        { code: 'en', name: 'English' },
        { code: 'es', name: 'Español' },
      ]),
    );
    expect(languages.some((language) => language.code === 'xx')).toBe(false);
  });
});
