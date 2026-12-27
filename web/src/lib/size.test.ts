import { describe, expect, it } from 'vitest';
import { i18n } from '../from-app/i18n.svelte';
import { size } from './size';

// French puts a narrow or a non-breaking space before a unit: any space, for the test.
const said = (bytes: number) => size(bytes).replace(/\s/g, ' ');

describe('a size, in the reader’s language', () => {
  it('is said in the largest unit it reaches, with one decimal at most', () => {
    expect(said(1_288_490_189)).toBe('1,2 Go');
    expect(said(2_147_483_648)).toBe('2 Go');
    expect(said(33_554_432)).toBe('32 Mo');
    expect(said(1536)).toBe('1,5 ko');
    expect(said(0)).toBe('0 octet');
    expect(said(1000)).toMatch(/^1 000 octets$/);
  });

  it('rounds down, so that what is held never reads as the limit while there is room', () => {
    expect(said(33_554_431)).toBe('31,9 Mo');
  });

  it('is said in English to who reads English', () => {
    try {
      i18n.lang = 'en';
      expect(said(1_288_490_189)).toBe('1.2 GB');
      expect(said(1000)).toBe('1,000 bytes');
    } finally {
      i18n.lang = 'fr';
    }
  });
});
