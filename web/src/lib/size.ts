// A number of bytes, in the reader's language: « 1,2 Go ». The units count 1,024 of the one below,
// as the server's « 32 MB ».

import { locale } from '../from-app/i18n.svelte';

const UNITS = ['byte', 'kilobyte', 'megabyte', 'gigabyte', 'terabyte'] as const;

export function size(bytes: number): string {
  let unit = 0;
  let held = bytes;
  while (held >= 1024 && unit < UNITS.length - 1) {
    held /= 1024;
    unit += 1;
  }
  const format = new Intl.NumberFormat(locale(), {
    style: 'unit',
    unit: UNITS[unit],
    // « 1000 byte » in the short form: bytes are said in full.
    unitDisplay: unit ? 'short' : 'long',
    maximumFractionDigits: 1,
    // Down: what is held never reads as the limit while there is room.
    roundingMode: 'floor',
  } as Intl.NumberFormatOptions);
  return format.format(held);
}
