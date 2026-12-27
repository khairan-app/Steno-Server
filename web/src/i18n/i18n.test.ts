import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import en from './en';

const src = fileURLToPath(new URL('..', import.meta.url));
const sources = readdirSync(src, { recursive: true, encoding: 'utf8' })
  .filter((file) => /\.(svelte|ts)$/.test(file) && !file.endsWith('.test.ts') && !file.includes('i18n'))
  .map((file) => readFileSync(join(src, file), 'utf8'));

/** The French texts the code asks for, whole in the call. */
const asked = new Set(
  sources.flatMap((code) => [
    ...[...code.matchAll(/(?<![\w.])tk?\(\s*'((?:[^'\\\n]|\\.)*)'/g)].map((m) => m[1]),
    // `tn(n, one, many)` asks for both.
    ...[...code.matchAll(/(?<![\w.])tn\([^'\n]*?,\s*'((?:[^'\\\n]|\\.)*)',\s*'((?:[^'\\\n]|\\.)*)'/g)].flatMap((m) => [m[1], m[2]]),
  ]),
);
const placeholders = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();

describe('the two languages', () => {
  it('has an English text for every French one', () => {
    expect(asked.size).toBeGreaterThan(10);
    expect([...asked].filter((fr) => !(fr in en))).toEqual([]);
  });

  it('keeps no English text that nothing asks for', () => {
    expect(Object.keys(en).filter((fr) => !asked.has(fr))).toEqual([]);
  });

  it('has the same placeholders in both', () => {
    for (const [fr, english] of Object.entries(en)) expect(placeholders(english), fr).toEqual(placeholders(fr));
  });
});
