// Projects, roles and people, as the API gives them and as the pages say them.

import { t } from '../from-app/i18n.svelte';
import { until } from './dates';

export type Role = 'reader' | 'contributor' | 'owner';
export const ROLES: Role[] = ['reader', 'contributor', 'owner'];

export interface Storage {
  bytes: number;
  limit: number;
}

export interface Named {
  id: string;
  name: string;
}

/** A person: no name once an administrator had it erased. */
export interface Who {
  id: string;
  name: string | null;
}

export const nameOf = ({ name }: Who) => name ?? t('ancien membre');

/** A sentence that begins with the words for no name takes its capital. */
export const opening = (sentence: string) =>
  sentence.startsWith(t('ancien membre')) ? sentence.charAt(0).toUpperCase() + sentence.slice(1) : sentence;

export interface Member extends Named {
  role: Role;
  closed: boolean;
  /** The role given by name, when one was: the rest comes through `through`. */
  own_role: Role | null;
  granted_by: Who | null;
  granted_at: string | null;
  by_administrator: boolean;
  through: string[];
  /** When the role given by name ends. */
  ends_at: string | null;
}

/** The role a group of the directory has in a project. */
export interface GroupRole extends Named {
  role: Role;
  granted_by: Who;
  granted_at: string;
  by_administrator: boolean;
}

export interface Project {
  id: string;
  name: string;
  role: Role | null;
  archived: boolean;
  may_manage: boolean;
  members: Member[];
  groups: GroupRole[];
  /** What it holds of its limit, for who may share there; `null` when there is none to say. */
  storage: Storage | null;
}

export interface HistoryEvent {
  at: string;
  action: string;
  by: Who | null;
  person: Who | null;
  role: Role | null;
  by_administrator: boolean;
  group: Named | null;
  source: Source | null;
  ends_at: string | null;
}

/** What told the server who is in a group. */
export type Source = 'sign_in' | 'directory';

/** A role given to, or gained through, a group of the directory: the history and the log say it alike. */
export function groupSentence(event: { action: string; source: Source | null }, vars: { by: string; person: string; role: string; group: string }): string | null {
  const learnt = event.source === 'sign_in' ? t(', appris à sa connexion') : event.source === 'directory' ? t(', appris en redemandant à l’annuaire') : '';
  const said = { ...vars, learnt };
  switch (event.action) {
    case 'group_role_granted':
      return t('{by} a donné au groupe {group} le rôle : {role}.', said);
    case 'group_role_changed':
      return t('{by} a changé le rôle du groupe {group} : {role}.', said);
    case 'group_role_removed':
      return t('{by} a retiré son rôle au groupe {group}.', said);
    case 'role_gained_by_group':
      return t('{person} a reçu le rôle « {role} » par le groupe {group}{learnt}.', said);
    case 'role_changed_by_group':
      return t('{person} a maintenant le rôle « {role} » par le groupe {group}{learnt}.', said);
    case 'role_lost_by_group':
      return t('{person} n’a plus le rôle « {role} » avec le groupe {group}{learnt}.', said);
    default:
      return null;
  }
}

/** A role given to a person, or its end: the history and the log say it alike. */
export function roleSentence(
  event: { action: string; ends_at: string | null },
  vars: { by: string; person: string; role: string },
  self: boolean,
): string | null {
  const ending = (said: string) => (event.ends_at ? `${said} ${t('Jusqu’au {date}.', { date: until(event.ends_at) })}` : said);
  switch (event.action) {
    case 'role_granted':
      return ending(self ? t('{by} a rejoint le projet, rôle : {role}.', vars) : t('{by} a ajouté {person}, rôle : {role}.', vars));
    case 'role_changed':
      return ending(t('{by} a changé le rôle de {person} : {role}.', vars));
    case 'role_end_changed':
      return event.ends_at
        ? ending(t('{by} a changé la fin du rôle de {person}.', vars))
        : t('{by} a retiré la date de fin du rôle de {person}.', vars);
    case 'role_ended':
      return t('Le rôle de {person} a pris fin : {role}.', vars);
    default:
      return null;
  }
}

export function roleName(role: Role): string {
  return { reader: t('Lecteur'), contributor: t('Contributeur'), owner: t('Propriétaire') }[role];
}

export function roleCan(role: Role): string {
  return {
    reader: t('Lit les réunions du projet.'),
    contributor: t('Lit les réunions et en partage depuis l’application.'),
    owner: t('Partage, gère les membres et le nom du projet, et peut retirer une réunion.'),
  }[role];
}

/**
 * Whether what was typed is the name shown. A page shows several spaces as one, and an accent can be
 * typed two ways: neither is held against who types.
 */
export function sameName(typed: string, name: string): boolean {
  const seen = (s: string) => s.normalize('NFC').replace(/\s+/g, ' ').trim();
  return seen(typed) !== '' && seen(typed) === seen(name);
}

/** One event of a project's history, as a sentence. */
export const sentence = (event: HistoryEvent): string => opening(said(event));

function said(event: HistoryEvent): string {
  const by = event.by ? nameOf(event.by) : t('Le serveur');
  const person = event.person ? nameOf(event.person) : '';
  const role = event.role ? roleName(event.role) : '';
  const vars = { by, person, role };
  const group = event.group ? event.group.name || event.group.id.slice(0, 8) : '';
  switch (event.action) {
    case 'project_created':
      return t('{by} a créé le projet.', vars);
    case 'project_renamed':
      return t('{by} a renommé le projet.', vars);
    case 'project_archived':
      return t('{by} a archivé le projet.', vars);
    case 'project_reopened':
      return t('{by} a rouvert le projet.', vars);
    case 'role_removed':
      return event.by?.id === event.person?.id ? t('{by} a quitté le projet.', vars) : t('{by} a retiré {person} du projet.', vars);
    case 'template_taken':
      return t('{by} a envoyé le modèle du projet, avec son contexte.', vars);
    case 'meeting_removed':
      return t('{by} a retiré une réunion partagée par {person}.', vars);
    default:
      return roleSentence(event, vars, event.by?.id === event.person?.id) ?? groupSentence(event, { ...vars, group }) ?? t('Le projet a changé.');
  }
}
