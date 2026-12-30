import { cleanup, fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from '../../lib/api';
import type { DeviceInfo } from '../../lib/api/types';
import { relay } from '../../lib/relay.svelte';
import Relay from './Relay.svelte';

const HOMEFLIGHT = 'https://relay.homeflight.app';
let using: string | null;
let connected: boolean | null;

beforeEach(() => {
  using = HOMEFLIGHT;
  connected = true;
  const device: DeviceInfo = { name: 'PC', identity: '0', platform: 1, relayUrl: null };
  vi.spyOn(api, 'device').mockImplementation(async () => ({ ...device, relayUrl: using }));
  vi.spyOn(api, 'diagnostics').mockImplementation(async () => ({
    directBytes: 0,
    relayBytes: 0,
    relayConnected: connected,
    version: '1',
  }));
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
  localStorage.clear();
  Object.assign(relay, { own: null, tried: null, said: '' });
});

const row = () => screen.getByRole('button', { name: /^Relay/ });
const says = (value: string) => vi.waitFor(() => expect(row().textContent).toContain(value));
const radio = (name: RegExp) => screen.getByRole('radio', { name }) as HTMLInputElement;
const field = () => screen.getByRole('textbox', { name: 'Relay address' }) as HTMLInputElement;
const connect = () => screen.getByRole('button', { name: 'Connect' }) as HTMLButtonElement;
const type = (value: string) => fireEvent.input(field(), { target: { value } });

/** The engine: it takes a relay when `answer` lets it. */
const engine = (answer: () => Promise<void> = async () => {}) =>
  vi.spyOn(api, 'setRelay').mockImplementation(async (relay) => {
    await answer();
    using = relay.url;
  });

async function open(value: string): Promise<void> {
  render(Relay);
  await says(value);
  await fireEvent.click(row());
}

describe('the row', () => {
  it('says_homeflight_and_whether_it_is_connected_as_it_comes_and_goes', async () => {
    vi.useFakeTimers();
    render(Relay);
    await vi.advanceTimersByTimeAsync(0);
    expect(row().textContent).toContain('Homeflight · Connected');
    connected = false;
    await vi.advanceTimersByTimeAsync(6000);
    expect(row().textContent).toContain('Homeflight · Not connected');
  });

  it('says_only_which_it_is_while_the_engine_does_not_call_yet', async () => {
    connected = null;
    render(Relay);
    await says('Homeflight');
    expect(row().textContent).not.toMatch(/connected/i);
  });

  it('says_the_host_of_another', async () => {
    using = 'https://my.example:8443';
    render(Relay);
    await says('my.example:8443 · Connected');
  });

  it('opens_and_closes_what_is_under_it', async () => {
    await open('Homeflight');
    expect(row().getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByText(/It keeps no files/)).toBeTruthy();
    expect(radio(/^Homeflight Recommended · relay\.homeflight\.app/).checked).toBe(true);
    expect(screen.queryByRole('textbox')).toBeNull();
    await fireEvent.click(row());
    expect(screen.queryByRole('radio')).toBeNull();
  });
});

describe('another relay', () => {
  it('a_word_kept_by_an_older_version_can_be_connected_to', async () => {
    localStorage.setItem('hf.relay', 'nas');
    const set = engine();
    await open('Homeflight');
    await fireEvent.click(radio(/^Another relay/));
    expect(field().value).toBe('https://nas');
    await fireEvent.click(connect());
    expect(set.mock.calls[0]![0].url).toBe('https://nas');
  });

  it('changes_nothing_until_it_is_connected_and_an_empty_address_cannot_be', async () => {
    const set = engine();
    await open('Homeflight');
    await fireEvent.click(radio(/^Another relay/));
    expect(connect().disabled).toBe(true);
    await type('   ');
    expect(connect().disabled).toBe(true);
    await fireEvent.submit(field().form!);
    expect(set).not.toHaveBeenCalled();
    expect(row().textContent).toContain('Homeflight · Connected');
  });

  it('a_bare_host_is_tried_first_and_then_it_is_the_one_in_use', async () => {
    let answer = (): void => {};
    const set = engine(() => new Promise((done) => (answer = done)));
    await open('Homeflight');
    await fireEvent.click(radio(/^Another relay/));
    await type(' My.example:8443/ ');
    // What Enter does in a field.
    await fireEvent.submit(field().form!);
    expect(set.mock.calls[0]![0].url).toBe('https://my.example:8443');
    expect(screen.getByText('Connecting…')).toBeTruthy();
    expect(connect().disabled).toBe(true);
    expect(row().textContent).toContain('Homeflight · Connected');
    // The engine opens its own connection after it said yes.
    connected = false;
    answer();
    expect(await screen.findByText('Connected to my.example:8443')).toBeTruthy();
    expect(row().textContent).toContain('my.example:8443 · Connected');
  });

  it('one_that_goes_away_later_is_no_longer_said_to_be_connected', async () => {
    vi.useFakeTimers();
    engine();
    render(Relay);
    await vi.advanceTimersByTimeAsync(0);
    await fireEvent.click(row());
    await fireEvent.click(radio(/^Another relay/));
    await type('my.example');
    await fireEvent.click(connect());
    await vi.advanceTimersByTimeAsync(0);
    expect(screen.getByText('Connected to my.example')).toBeTruthy();
    connected = false;
    await vi.advanceTimersByTimeAsync(6000);
    expect(row().textContent).toContain('my.example · Not connected');
    expect(screen.queryByText('Connected to my.example')).toBeNull();
  });

  it('one_that_does_not_answer_is_said_and_can_be_put_right', async () => {
    engine(() => Promise.reject({ code: 'relay' }));
    await open('Homeflight');
    await fireEvent.click(radio(/^Another relay/));
    await type('my.example');
    await fireEvent.click(connect());
    expect(await screen.findByText(/That relay does not answer/)).toBeTruthy();
    expect(row().textContent).toContain('Homeflight · Connected');
    expect(field().value).toBe('my.example');
    await type('my.example.org');
    expect(screen.queryByText(/does not answer/)).toBeNull();
  });

  for (const address of [
    'relay.homeflight.app',
    'https://Relay.homeflight.app/',
    'relay.homeflight.app:443',
  ])
    it(`"${address}"_is_homeflights`, async () => {
      const set = engine();
      await open('Homeflight');
      await fireEvent.click(radio(/^Another relay/));
      await type(address);
      await fireEvent.click(connect());
      expect(set.mock.calls[0]![0].url).toBe(HOMEFLIGHT);
      expect(await screen.findByText('Connected to Homeflight')).toBeTruthy();
      expect(radio(/^Homeflight/).checked).toBe(true);
    });

  it('homeflights_host_with_another_port_is_another_relay', async () => {
    const set = engine();
    await open('Homeflight');
    await fireEvent.click(radio(/^Another relay/));
    await type('relay.homeflight.app:9443');
    await fireEvent.click(connect());
    expect(set.mock.calls[0]![0].url).toBe('https://relay.homeflight.app:9443');
    expect(await screen.findByText('Connected to relay.homeflight.app:9443')).toBeTruthy();
    expect(radio(/^Another relay/).checked).toBe(true);
  });

  it('a_device_with_homeflights_address_of_before_changes_by_choosing_homeflight', async () => {
    using = 'https://relay.homeflight.app:8443';
    const set = engine();
    await open('relay.homeflight.app:8443 · Connected');
    await fireEvent.click(radio(/^Homeflight/));
    await says('Homeflight · Connected');
    expect(set.mock.calls[0]![0].url).toBe(HOMEFLIGHT);
  });

  for (const [address, url] of [
    ['nas:8443', 'https://nas:8443'],
    ['https://nas', 'https://nas'],
    ['localhost', 'https://localhost'],
    ['192.168.1.20', 'https://192.168.1.20'],
    ['[::1]:8443', 'https://[::1]:8443'],
  ] as const)
    it(`"${address}"_is_tried_and_can_be_tried_again`, async () => {
      const set = engine();
      await open('Homeflight');
      await fireEvent.click(radio(/^Another relay/));
      await type(address);
      await fireEvent.click(connect());
      await screen.findByText(/^Connected to/);
      // What the field says now is as good.
      await fireEvent.click(connect());
      expect(set.mock.calls.map(([relay]) => relay.url)).toEqual([url, url]);
    });

  for (const address of [
    'not an address',
    'http://my.example',
    'https://',
    'asa',
    ' asa ',
    'asa/',
    'asa.',
    '1.2.3.999',
    'my.example:99999',
    'my%20relay.example',
  ]) {
    it(`"${address}"_is_badly_written_and_is_not_tried`, async () => {
      const set = engine();
      await open('Homeflight');
      await fireEvent.click(radio(/^Another relay/));
      await type(address);
      await fireEvent.click(connect());
      expect(screen.getByText('This address is not valid')).toBeTruthy();
      expect(set).not.toHaveBeenCalled();
    });
  }
});

describe('back to Homeflight', () => {
  beforeEach(() => (using = 'https://my.example:8443'));

  it('is_one_click_and_the_address_stays_for_the_next_time', async () => {
    const set = engine();
    await open('my.example');
    expect(field().value).toBe('my.example:8443');
    await fireEvent.click(radio(/^Homeflight/));
    expect(await screen.findByText('Connected to Homeflight')).toBeTruthy();
    expect(set).toHaveBeenCalledExactlyOnceWith({
      url: HOMEFLIGHT,
      dev: false,
      pinCert: null,
      irohRelay: null,
      irohPinCert: null,
    });
    cleanup();
    await open('Homeflight');
    await fireEvent.click(radio(/^Another relay/));
    expect(field().value).toBe('my.example:8443');
  });

  it('that_fails_is_said_and_the_other_is_still_chosen', async () => {
    engine(() => Promise.reject({ code: 'offline' }));
    await open('my.example');
    await fireEvent.click(radio(/^Homeflight/));
    expect(await screen.findByText(/still in use/)).toBeTruthy();
    expect(radio(/^Another relay/).checked).toBe(true);
    expect(radio(/^Homeflight/).checked).toBe(false);
  });

  it('a_second_choice_waits_for_the_first', async () => {
    const set = engine(() => new Promise(() => {}));
    await open('my.example');
    await fireEvent.click(radio(/^Homeflight/));
    await fireEvent.click(radio(/^Another relay/));
    expect(radio(/^Homeflight/).checked).toBe(true);
    expect(set).toHaveBeenCalledOnce();
  });
});

it('no_text_of_the_page_says_server', async () => {
  const pages = import.meta.glob<string>('../**/*.svelte', {
    query: '?raw',
    import: 'default',
    eager: true,
  });
  const texts = import.meta.glob<Record<string, string>>('$i18n/*.json', {
    eager: true,
    import: 'default',
  });
  const keys = [
    ...Object.values(pages)
      .join()
      .matchAll(/'([a-z]+\.[a-z0-9_]+)'/g),
  ].map((m) => m[1]!);
  expect(keys).toContain('relay.title');
  for (const [file, all] of Object.entries(texts))
    for (const key of keys)
      expect(all[key] ?? '', `${file} ${key}`).not.toMatch(/serv(er|idor|eur)\b/i);
});

describe('before the first pairing', () => {
  it('one_that_does_not_answer_says_what_going_on_will_use', async () => {
    const refuses = async () => Promise.reject({ code: 'offline' });
    const set = engine(refuses);
    render(Relay, { first: true });
    await says('Homeflight');
    await fireEvent.click(row());
    await fireEvent.click(radio(/^Another relay/));
    await type('my.example');
    await fireEvent.click(connect());
    expect(await screen.findByText(/If you go on, Homeflight’s will be used/)).toBeTruthy();
    // With one of one's own in use, that one stays.
    set.mockImplementation(async (relay) => void (using = relay.url));
    await fireEvent.click(connect());
    expect(await screen.findByText('Connected to my.example')).toBeTruthy();
    set.mockImplementation(refuses);
    await type('other.example');
    await fireEvent.click(connect());
    expect(await screen.findByText(/The one you had is still in use/)).toBeTruthy();
  });
});

describe('a try with Settings closed', () => {
  it('one_that_failed_keeps_its_address_for_the_next_time_also_after_a_restart', async () => {
    engine(() => Promise.reject({ code: 'relay' }));
    await open('Homeflight');
    await fireEvent.click(radio(/^Another relay/));
    await type('my.example:8443');
    await fireEvent.click(connect());
    await screen.findByText(/does not answer/);
    cleanup();
    expect(relay).toEqual({ own: null, tried: null, said: '' });
    await open('Homeflight');
    expect(radio(/^Homeflight/).checked).toBe(true);
    await fireEvent.click(radio(/^Another relay/));
    expect(field().value).toBe('my.example:8443');
  });

  it('what_was_said_on_the_first_page_is_not_said_once_something_is_joined', async () => {
    Object.assign(relay, { tried: 'my.example', said: 'relay.silent_first' });
    render(Relay);
    await says('Homeflight');
    expect(row().getAttribute('aria-expanded')).toBe('false');
    await fireEvent.click(row());
    expect(screen.queryByText(/If you go on/)).toBeNull();
  });

  it('one_still_under_way_is_found_there_and_its_end_too', async () => {
    let fail = (): void => {};
    engine(() => new Promise((_, no) => (fail = () => no({ code: 'offline' }))));
    await open('Homeflight');
    await fireEvent.click(radio(/^Another relay/));
    await type('my.example');
    await fireEvent.click(connect());
    cleanup();
    render(Relay);
    await says('Homeflight');
    expect(screen.getByText('Connecting…')).toBeTruthy();
    expect(field().value).toBe('my.example');
    expect(connect().disabled).toBe(true);
    fail();
    expect(await screen.findByText(/That relay does not answer/)).toBeTruthy();
    // What is typed now is not taken away.
    await type('my.example.org');
    expect(field().value).toBe('my.example.org');
  });
});
