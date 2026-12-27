// The language of the interface. French is the source language: a text is written
// `t('Texte en français')`, and its English is in `../i18n/en.ts`, under the French text itself.
// `i18n.test.ts` fails when one is missing. MIT, see README.md.

import en from '../i18n/en';
import { unbreakable } from './unbreakable';

export type Lang = 'fr' | 'en';
export type LangPref = 'auto' | Lang;

/** The person's choice, kept in the browser only when it is not the browser's own language. */
const KEY = 'khairan.language';

function systemLang(): Lang {
  const l = navigator.languages?.[0] || navigator.language || 'fr';
  return l.toLowerCase().startsWith('fr') ? 'fr' : 'en';
}

export function savedLang(): LangPref {
  try {
    const saved = localStorage.getItem(KEY);
    return saved === 'fr' || saved === 'en' ? saved : 'auto';
  } catch {
    return 'auto';
  }
}

const resolve = (pref: LangPref): Lang => (pref === 'auto' ? systemLang() : pref);

export const i18n = $state<{ pref: LangPref; lang: Lang }>({ pref: 'auto', lang: 'fr' });

/** Applies a choice and remembers it. */
export function setLang(pref: LangPref): void {
  i18n.pref = pref;
  i18n.lang = resolve(pref);
  document.documentElement.lang = i18n.lang;
  try {
    if (pref === 'auto') localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, pref);
  } catch {
    // Storage refused: the choice lasts as long as the page.
  }
}

/** A text in the interface's language. What `vars` holds is put in as it is. */
export function t(fr: string, vars?: Record<string, string | number>): string {
  const s = i18n.lang === 'fr' ? unbreakable(fr) : ((en as Record<string, string>)[fr] ?? fr);
  return vars ? s.replace(/\{(\w+)\}/g, (m, k: string) => (k in vars ? String(vars[k]) : m)) : s;
}

/** Marks a text to translate later, for tables made before the language is known. */
export function tk(fr: string): string {
  return fr;
}

/** Singular or plural, with `{n}`. */
export function tn(n: number, one: string, many: string, vars?: Record<string, string | number>): string {
  return t(n > 1 || (i18n.lang === 'en' && n === 0) ? many : one, { n, ...vars });
}

/**
 * Locale for `Intl`: the first of the browser's languages that is the interface's and names a
 * region, so that an American browser gets `en-US`; otherwise `en-GB` or `fr-FR`.
 */
export function locale(): string {
  for (const tag of navigator.languages ?? []) {
    try {
      const l = new Intl.Locale(tag);
      if (l.language === i18n.lang && l.region) return l.toString();
    } catch {
      // Not a language tag: ignored.
    }
  }
  return i18n.lang === 'en' ? 'en-GB' : 'fr-FR';
}
