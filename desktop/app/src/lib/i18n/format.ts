import { currentLocale } from './index';

const SIX_DAYS_MS = 6 * 24 * 60 * 60 * 1000;

export function time(unix: number): string {
  return new Intl.DateTimeFormat(currentLocale(), {
    hour: '2-digit',
    minute: '2-digit',
    hourCycle: 'h23',
  }).format(new Date(unix * 1000));
}

export function dateTime(unix: number): string {
  const when = new Date(unix * 1000);
  const near = Math.abs(Date.now() - when.getTime()) <= SIX_DAYS_MS;
  return new Intl.DateTimeFormat(
    currentLocale(),
    near
      ? { weekday: 'long', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' }
      : { year: 'numeric', month: 'long', day: 'numeric' },
  ).format(when);
}

const UNITS: [number, Intl.NumberFormatOptions['unit']][] = [
  [1e12, 'terabyte'],
  [1e9, 'gigabyte'],
  [1e6, 'megabyte'],
  [1e3, 'kilobyte'],
  [1, 'byte'],
];

export function bytes(n: number): string {
  let unit: Intl.NumberFormatOptions['unit'] = 'byte';
  let value = n;
  for (const [size, name] of UNITS) {
    if (n >= size) {
      unit = name;
      value = n / size;
      break;
    }
  }
  return new Intl.NumberFormat(currentLocale(), {
    style: 'unit',
    unit,
    unitDisplay: 'short',
    maximumFractionDigits: 1,
  }).format(value);
}
