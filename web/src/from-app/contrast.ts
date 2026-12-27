// The WCAG contrast ratio, and the tokens of `tokens.css` as the two themes paint them.

export type Rgba = [number, number, number, number];

export function colour(value: string): Rgba {
  const hex = value.match(/^#([0-9a-f]{6})$/i);
  if (hex) return [...[0, 2, 4].map((i) => parseInt(hex[1].slice(i, i + 2), 16)), 1] as Rgba;
  const rgba = value.match(/^rgba\(\s*(\d+),\s*(\d+),\s*(\d+),\s*([\d.]+)\)$/);
  if (rgba) return rgba.slice(1).map(Number) as Rgba;
  throw new Error(`not a colour: ${value}`);
}

/** `fg` painted over the opaque `bg`. */
export const over = (fg: Rgba, bg: Rgba): Rgba => [...[0, 1, 2].map((i) => fg[i] * fg[3] + bg[i] * (1 - fg[3])), 1] as Rgba;

const channel = (c: number) => {
  const s = c / 255;
  return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
};
const luminance = ([r, g, b]: Rgba) => 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);

/** The ratio of `fg`, translucent or not, on the opaque `bg`. */
export function contrast(fg: Rgba, bg: Rgba): number {
  const [hi, lo] = [luminance(over(fg, bg)), luminance(bg)].sort((a, b) => b - a);
  return (hi + 0.05) / (lo + 0.05);
}

/** Every colour token of a `tokens.css`, as one theme shows it. */
export function tokens(css: string, theme: 'light' | 'dark'): Record<string, Rgba> {
  const found: Record<string, Rgba> = {};
  const value = String.raw`(#[0-9a-f]{6}|rgba\([^)]*\))`;
  for (const m of css.matchAll(new RegExp(String.raw`--([\w-]+):\s*light-dark\(${value},\s*${value}\);`, 'gi'))) {
    found[m[1]] = colour(m[theme === 'light' ? 2 : 3]);
  }
  for (const m of css.matchAll(new RegExp(String.raw`--([\w-]+):\s*${value};`, 'gi'))) found[m[1]] = colour(m[2]);
  return found;
}
