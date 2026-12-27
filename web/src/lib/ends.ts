// The end of a role: chosen as a day, sent as the instant that day ends where the person is.

import type { Role } from './projects';

const pad = (n: number) => String(n).padStart(2, '0');

/** `YYYY-MM-DD` here, as a date field takes it. */
export const dateValue = (at: Date) => `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;

/** The instant a day ends here, in milliseconds. */
export function endOfDay(date: string): number {
  const [year, month, day] = date.split('-').map(Number);
  const at = new Date(2000, 0, 1);
  at.setFullYear(year, month - 1, day + 1);
  at.setHours(0, 0, 0, 0);
  return at.getTime();
}

/** The last day of what ends at this instant. */
export const lastDay = (rfc3339: string) => new Date(Date.parse(rfc3339) - 1);

/** What the page holds while the end is chosen; `was` is the end the role has now. */
export interface End {
  on: boolean;
  date: string;
  was: string | null;
}

export const endOf = (was: string | null): End => ({ on: was !== null, date: was ? dateValue(lastDay(was)) : '', was });

/** The part of the request that says the end. An owner's role has none. */
export function endsAsked(end: End, role: Role): { ends_at?: string } {
  if (role === 'owner' || !end.on) return {};
  // A day left as it was keeps its instant: it may have been chosen in another time zone.
  if (end.was && end.date === dateValue(lastDay(end.was))) return { ends_at: String(Date.parse(end.was)) };
  return { ends_at: String(endOfDay(end.date)) };
}

const DAY = 24 * 3600 * 1000;

/** Whether a role ends within two weeks: those come first in a list, and are said to. */
export const endsSoon = (ends_at: string | null) => ends_at !== null && Date.parse(ends_at) - Date.now() <= 14 * DAY;
