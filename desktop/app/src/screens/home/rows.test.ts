import { stores } from '../../lib/stores.svelte';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import type { Transfer } from '../../lib/api/types';
import { setLanguage } from '../../lib/i18n';
import { counted, days, glyph, kindOf, sub, title } from './rows';

beforeAll(() => setLanguage('en'));
afterAll(() => setLanguage('system'));

function transfer(overrides: Partial<Transfer> = {}): Transfer {
  return {
    id: 't',
    direction: 'sent',
    peer: 'p',
    peerName: 'Study',
    names: ['a.pdf'],
    bytes: 1,
    state: { kind: 'delivered', time: 0 },
    phrase: { key: 'state.delivered', params: [['time', '0']] },
    updated: 0,
    folder: null,
    path: null,
    note: null,
    action: null,
    ...overrides,
  };
}

describe('rows', () => {
  it('jpg_and_mp4_are_photos_and_videos', () => {
    expect(kindOf(['a.JPG', 'b.heic'])).toBe('photos');
    expect(kindOf(['a.MOV'])).toBe('videos');
    expect(kindOf(['a.jpg', 'b.mp4'])).toBe('media');
    expect(kindOf(['a.jpg', 'b.pdf'])).toBe('files');
    expect(kindOf([])).toBe('files');
    expect(counted('row.sent_', ['a.MOV'], { name: 'Ana' })).toBe('1 video to Ana');
    expect(counted('thing.', ['a.jpg', 'b.mp4'])).toBe('2 photos and videos');
    expect(title(transfer({ names: ['a.jpg', 'b.mp4'] }))).toBe('2 photos and videos to Study');
  });

  it('videos_only_have_their_own_glyph', () => {
    expect(glyph(transfer({ names: ['a.mov', 'b.mp4'] }))).toBe('video');
    expect(glyph(transfer({ names: ['a.jpg', 'b.mp4'] }))).toBe('image');
  });

  it('one_pdf_is_named', () => {
    expect(title(transfer())).toBe('a.pdf to Study');
    expect(title(transfer({ direction: 'received' }))).toBe('a.pdf from Study');
  });

  it('a_mixed_send_is_files', () => {
    expect(title(transfer({ names: ['a.jpg', 'b.pdf'] }))).toBe('2 files to Study');
  });

  it('a_received_link_shows_its_host', () => {
    const link = transfer({ direction: 'received', note: { linkHost: 'elpais.com', text: null } });
    expect(title(link)).toBe('Link from Study');
    expect(sub(link)).toBe('elpais.com');
  });

  it('a_persons_files_say_their_directory', () => {
    const at = (path: string) => sub(transfer({ direction: 'received', path }));
    expect(at('/home/me/Downloads/Homeflight/Ana')).toBe('Downloads › Homeflight › Ana');
    expect(at('C:\\Users\\me\\Downloads\\Homeflight\\Ana')).toBe('Downloads › Homeflight › Ana');
    expect(at('/home/me/Downloads/Homeflight')).toBe('Downloads › Homeflight');
    // With another folder chosen its name is enough, and what landed before says where it is.
    const standard = '/home/me/Downloads/Homeflight';
    stores.inbox = { path: '/media/disk/Photos', standard };
    expect(at('/media/disk/Photos')).toBe('Photos');
    expect(at('/media/disk/Photos/Ana')).toBe('Ana');
    expect(at(standard)).toBe('Downloads › Homeflight');
    expect(at(`${standard}/Ana`)).toBe('Downloads › Homeflight › Ana');
    expect(at('/home/me/Before')).toBe('Before');
    stores.inbox = null;
  });

  it('a_delivered_send_says_delivered', () => {
    expect(sub(transfer())).toBe('Delivered');
  });

  it('another_year_is_said', () => {
    const now = new Date(2027, 0, 5, 12).getTime() / 1000;
    const [day] = days([transfer({ updated: new Date(2026, 11, 17, 9).getTime() / 1000 })], now);
    expect(day?.label).toBe('Thursday, December 17, 2026');
  });

  it('today_and_yesterday_are_grouped', () => {
    const now = new Date(2026, 11, 22, 12).getTime() / 1000;
    const groups = days(
      [
        transfer({ id: 'old', updated: now - 5 * 86400 }),
        transfer({ id: 'now', updated: now - 60 }),
        transfer({ id: 'y', updated: now - 86400 }),
      ],
      now,
    );
    expect(groups.map((g) => g.label)).toEqual(['Today', 'Yesterday', 'Thursday, December 17']);
  });

  it('a_send_on_its_way_writes_no_percentage', () => {
    const state = { kind: 'sending', percent: 40 } as const;
    const params: [string, string][] = [
      ['name', 'Ana'],
      ['percent', '40'],
    ];
    const x = transfer({ direction: 'sent', state, phrase: { key: 'state.sending', params } });
    expect(sub(x)).toBe(`Sending to ${x.peerName}`);
  });
});
