import { afterEach, expect, it, vi } from 'vitest';
import { note, written } from './paste';

afterEach(() => vi.unstubAllGlobals());

it('a_link_is_one_also_where_the_webview_cannot_tell', () => {
  // macOS 13: Safari 16 has no `URL.canParse`.
  class Old extends URL {
    static override canParse = undefined as unknown as typeof URL.canParse;
  }
  vi.stubGlobal('URL', Old);
  expect(note('https://a.example')).toEqual({ kind: 'link', url: 'https://a.example' });
  expect(note('http://[')).toEqual({ kind: 'text', text: 'http://[' });
});

function data(text: string, files: File[], types = ['text/plain', 'Files']): DataTransfer {
  return { getData: () => text, files, types } as unknown as DataTransfer;
}

it('text_that_comes_with_its_own_picture_is_text', () => {
  // A cell copied in a spreadsheet, and a picture copied in a browser.
  const picture = new File(['x'], 'image.png', { type: 'image/png' });
  expect(written(data('12\t30', [picture]))).toBe('12\t30');
  expect(written(data('', [picture]))).toBe('');
  expect(written(data('hello', [], ['text/plain']))).toBe('hello');
});

it('text_that_comes_with_a_file_is_its_name', () => {
  const file = (name: string, type = '') => new File(['x'], name, { type });
  expect(written(data('report.pdf', [file('report.pdf', 'application/pdf')]))).toBe('');
  expect(written(data('image.png', [file('image.png', 'image/png')]))).toBe('');
  expect(written(data('a.png\rb.png', [file('a.png', 'image/png')]))).toBe('');
  // Two files of these names are no picture of a text.
  const two = [file('image.png', 'image/png'), file('image.jpg', 'image/jpeg')];
  expect(written(data('image.png\nimage.jpg', two))).toBe('');
  // The page is told that there are files, but not which.
  expect(written(data('Holiday', []))).toBe('');
});
