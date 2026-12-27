// Why a person reads a project: what the API says of it, and how a page words one reason.

import { t } from '../from-app/i18n.svelte';
import { day, until } from './dates';
import { nameOf, roleName, type Named, type Role, type Who } from './projects';

export interface Reason {
  role: Role;
  /** The group of the directory that holds the role; none when it was given by name. */
  group: Named | null;
  by: Who;
  at: string;
  by_administrator: boolean;
  ends_at: string | null;
}

export interface Access {
  id: string;
  name: string;
  archived: boolean;
  role: Role;
  reasons: Reason[];
}

export interface PersonAccess {
  projects: Access[];
  more: boolean;
  groups_at: string | null;
  groups_chosen: boolean;
  closed: boolean;
}

/** `self`: the person reading is the one it is about. */
export function reasonText(reason: Reason, self: boolean): string {
  const vars = { role: roleName(reason.role), by: nameOf(reason.by), date: day(reason.at), group: reason.group?.name ?? '' };
  const given = reason.group
    ? t('Par le groupe {group} : {role}, donné par {by} le {date}.', vars)
    : self
      ? t('Donné à votre nom : {role}, par {by} le {date}.', vars)
      : t('Donné à son nom : {role}, par {by} le {date}.', vars);
  const more = [
    reason.by_administrator ? t('Avec l’intervention d’un administrateur.') : '',
    reason.ends_at ? t('Jusqu’au {date}.', { date: until(reason.ends_at) }) : '',
  ];
  return [given, ...more].filter(Boolean).join(' ');
}
