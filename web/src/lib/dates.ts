import { locale } from '../from-app/i18n.svelte';

/** « 3 mars 2026 » */
export const day = (rfc3339: string) => new Intl.DateTimeFormat(locale(), { dateStyle: 'long' }).format(new Date(rfc3339));

/** « 3 mars 2026 à 14:05 » */
export const moment = (rfc3339: string) =>
  new Intl.DateTimeFormat(locale(), { dateStyle: 'long', timeStyle: 'short' }).format(new Date(rfc3339));
