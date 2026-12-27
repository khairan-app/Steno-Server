/** Without case nor accents: « lea » finds « Léa ». */
const plain = (s: string) => s.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();

/** Whether one of `texts` holds what was typed. */
export function matches(typed: string, ...texts: (string | null)[]): boolean {
  const wanted = plain(typed.trim());
  return texts.some((text) => plain(text ?? '').includes(wanted));
}
