import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import en from './en';

// Somebody who speaks to their computer names a button by what it shows: its accessible name has to
// hold those words (WCAG 2.5.3). Read from the sources, so that no button is left to what a browser
// test happens to draw.

const src = fileURLToPath(new URL('..', import.meta.url));
const buttons = readdirSync(src, { recursive: true, encoding: 'utf8' })
  .filter((file) => file.endsWith('.svelte'))
  .flatMap((file) => [...readFileSync(join(src, file), 'utf8').matchAll(/<button\b[\s\S]*?<\/button>/g)].map((m) => ({ file, button: m[0] })))
  .filter(({ button }) => button.includes('aria-label'));

const words = (text: string) => ` ${text.replace(/\{\w+\}/g, ' ').toLowerCase().match(/[\p{L}\p{N}]+/gu)?.join(' ') ?? ''} `;

describe('a button with an accessible name of its own', () => {
  // A button written another way fails here until this test can read it.
  const read = buttons.map(({ file, button }) => ({
    file,
    button,
    name: button.match(/aria-label=\{t\('((?:[^'\\\n]|\\.)*)'/)?.[1],
    shown: button.match(/>\s*\{t\('((?:[^'\\\n]|\\.)*)'\)\}\s*<\/button>$/)?.[1],
  }));

  it('is written so that both can be read', () => {
    expect(read.length).toBeGreaterThan(10);
    expect(read.filter(({ name, shown }) => !name || !shown).map(({ file, button }) => `${file}: ${button}`)).toEqual([]);
  });

  it.each([
    ['French', (fr: string) => fr],
    ['English', (fr: string) => (en as Record<string, string>)[fr]],
  ])('holds its visible text in %s', (_, said) => {
    const without = read
      .filter(({ name, shown }) => name && shown && !words(said(name)).includes(words(said(shown))))
      .map(({ file, name, shown }) => `${file}: « ${said(name!)} » does not hold « ${said(shown!)} »`);
    expect(without).toEqual([]);
  });
});
