import { locale } from '../from-app/i18n.svelte';

/** « 3 mars 2026 » */
export const day = (rfc3339: string) => new Intl.DateTimeFormat(locale(), { dateStyle: 'long' }).format(new Date(rfc3339));

/** As [`day`], for a date that is a day already (`2026-03-03`): no time zone moves it. */
export const calendarDay = (date: string) =>
  new Intl.DateTimeFormat(locale(), { dateStyle: 'long', timeZone: 'UTC' }).format(new Date(date));

/** « 3 mars 2026 à 14:05 » */
export const moment = (rfc3339: string) =>
  new Intl.DateTimeFormat(locale(), { dateStyle: 'long', timeStyle: 'short' }).format(new Date(rfc3339));

/** The last day of a role that ends at this instant, written as a day. */
export const until = (rfc3339: string) => day(new Date(Date.parse(rfc3339) - 1).toISOString());
