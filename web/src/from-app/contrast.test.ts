import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { contrast, over, tokens } from './contrast';

const css = readFileSync(new URL('tokens.css', import.meta.url), 'utf8');

describe.each(['light', 'dark'] as const)('the %s theme', (theme) => {
  const t = tokens(css, theme);
  const surfaces = ['bg', 'surface', 'surface-2'];

  it.each(['text', 'text-2', 'accent-text'])('writes --%s at 4.5:1 or more on every background (WCAG 1.4.3)', (ink) => {
    for (const s of surfaces) expect(contrast(t[ink], t[s]), s).toBeGreaterThanOrEqual(4.5);
  });

  // The application's faint text: captions, on the page and on cards, not on tinted blocks.
  it('writes --text-3 at 4.5:1 or more on the page and on cards', () => {
    for (const s of ['bg', 'surface']) expect(contrast(t['text-3'], t[s]), s).toBeGreaterThanOrEqual(4.5);
  });

  it('writes the label of a primary button at 4.5:1 or more, at rest and on hover', () => {
    for (const s of ['accent', 'accent-hover']) expect(contrast(t['accent-ink'], t[s]), s).toBeGreaterThanOrEqual(4.5);
  });

  it('writes the states at 4.5:1 or more on their tint and on the page', () => {
    for (const state of ['err', 'warn']) {
      for (const s of ['bg', 'surface']) {
        const ink = t[`${state}-text`];
        expect(contrast(ink, t[s]), `${state} on ${s}`).toBeGreaterThanOrEqual(4.5);
        expect(contrast(ink, over(t[`${state}-soft`], t[s])), `${state} on its tint on ${s}`).toBeGreaterThanOrEqual(4.5);
      }
    }
    expect(contrast([255, 255, 255, 1], t['live-solid'])).toBeGreaterThanOrEqual(4.5);
  });

  it('draws the focus ring and field borders at 3:1 or more (WCAG 1.4.11)', () => {
    for (const s of surfaces) {
      expect(contrast(t.focus, t[s]), s).toBeGreaterThanOrEqual(3);
      expect(contrast(t['field-border'], t[s]), s).toBeGreaterThanOrEqual(3);
    }
  });

  it('writes on the forest band at 4.5:1 or more', () => {
    for (const band of ['side-1', 'side-2', 'side-3']) {
      const glowing = over(t['side-glow'], t[band]);
      for (const ink of ['side-text', 'side-text-2', 'side-accent']) {
        expect(contrast(t[ink], glowing), `${ink} on ${band}`).toBeGreaterThanOrEqual(4.5);
      }
    }
  });
});
