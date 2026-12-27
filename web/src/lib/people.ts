// The list of « Personnes »: its order, and what one line says of a person.
import { t, tn } from '../from-app/i18n.svelte';
import { calendarDay } from './dates';

export interface Person {
  id: string;
  name: string | null;
  email: string | null;
  role: 'member' | 'admin';
  closed: boolean;
  projects: number;
  /** `2026-03-03`, in UTC: a day, never an hour. `null` when the log holds no sign-in of theirs. */
  last_sign_in: string | null;
  computers: number;
  browsers: number;
  groups: string[];
}

export type Order = 'name' | 'oldest' | 'connected';

export const isConnected = (p: Person) => p.computers + p.browsers > 0;

/** Open accounts, then closed ones, then those whose name was erased. */
const standing = (p: Person) => (p.name === null ? 2 : p.closed ? 1 : 0);

/** The server gives them by name: `sort` keeps that order between equals. */
export function ordered(people: Person[], order: Order): Person[] {
  if (order === 'name') return people;
  if (order === 'connected') return [...people].sort((a, b) => Number(isConnected(b)) - Number(isConnected(a)));
  // No sign-in in the log is the oldest of all.
  return [...people].sort((a, b) => standing(a) - standing(b) || (a.last_sign_in ?? '').localeCompare(b.last_sign_in ?? ''));
}

/** « 1 ordinateur, 2 navigateurs », or nothing. */
export function connected(p: Person): string {
  return [
    p.computers ? tn(p.computers, '{n} ordinateur', '{n} ordinateurs') : '',
    p.browsers ? tn(p.browsers, '{n} navigateur', '{n} navigateurs') : '',
  ]
    .filter(Boolean)
    .join(', ');
}

/** The small line under a name. Nothing for a name erased. */
export function about(p: Person): string {
  if (p.name === null) return '';
  return [
    p.last_sign_in ? t('Dernière connexion le {date}', { date: calendarDay(p.last_sign_in) }) : t('Aucune connexion dans le journal'),
    p.closed ? '' : isConnected(p) ? t('Connecté : {list}', { list: connected(p) }) : t('Rien de connecté'),
    p.groups.length ? t('Groupes : {names}', { names: p.groups.join(', ') }) : '',
  ]
    .filter(Boolean)
    .join(' · ');
}
