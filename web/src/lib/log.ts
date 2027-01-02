// The audit log, as the API gives it and as the pages say it.

import { t } from '../from-app/i18n.svelte';
import { moment } from './dates';
import { groupSentence, nameOf, opening, roleSentence, roleName, type Named, type Role, type Source, type Who } from './projects';
import { size } from './size';

/** The server's kinds of event, in its order. */
export const KINDS = ['sign_ins', 'projects', 'sharing', 'reading', 'administration', 'log'] as const;
export type Kind = (typeof KINDS)[number];

export function kindName(kind: Kind): string {
  return {
    sign_ins: t('Connexions et appareils'),
    projects: t('Projets et rôles'),
    sharing: t('Réunions partagées ou retirées'),
    reading: t('Lectures de réunions'),
    administration: t('Administration'),
    log: t('Le journal lui-même'),
  }[kind];
}

/** A meeting of an event, and who shared it when the log still says. */
export interface LoggedMeeting {
  id: string;
  shared_by: Who | null;
}

export interface LogEvent {
  at: string;
  action: string;
  interface: string;
  by_administrator: boolean;
  by: Who | null;
  person: Who | null;
  role: Role | null;
  project: Named | null;
  meeting: LoggedMeeting | null;
  /** The second of two that were linked, or are no longer. */
  other_meeting: LoggedMeeting | null;
  deleted_up_to: number | null;
  backup_at: string | null;
  group: Named | null;
  source: Source | null;
  ends_at: string | null;
  policy: string | null;
  policy_was: string | null;
  policy_now: string | null;
}

export interface LogPage {
  events: LogEvent[];
  next: string | null;
}

/** The start of an id: how a meeting is named, and whatever is gone. */
export const short = (id: string) => id.slice(0, 8);
export const called = (named: Who) => nameOf(named) || short(named.id);

export const UNKNOWN = () => t('Un événement que cette page ne connaît pas encore.');

const creators = (word: string | null) =>
  word === 'everyone' ? t('tout le monde') : word === 'administrators' ? t('les administrateurs') : t('les administrateurs et certains groupes');

/** A storage limit as an event says it: a number of bytes, or `none`. */
const limit = (value: string | null) => (value === null || value === 'none' ? t('aucune') : size(Number(value)));

/** A rule of the configuration that was not what it is when the server started. */
function policy(by: string, { policy, policy_was, policy_now }: LogEvent): string {
  const vars = { by, was: policy_was ?? '', now: policy_now ?? '' };
  switch (policy) {
    case 'transcripts_allowed':
      return policy_now === 'yes'
        ? t('{by} a changé la configuration : les transcriptions peuvent désormais être partagées.', vars)
        : t('{by} a changé la configuration : les transcriptions ne peuvent plus être partagées.', vars);
    case 'min_sync_interval_s':
      return t('{by} a changé le temps minimal entre deux synchronisations, en secondes : {was} avant, {now} maintenant.', vars);
    case 'allowed_groups':
      if (policy_was === policy_now) return t('{by} a changé la liste des groupes qui peuvent se connecter.', vars);
      return policy_now === 'everyone'
        ? t('{by} a changé qui peut se connecter : certains groupes avant, tout le monde maintenant.', vars)
        : t('{by} a changé qui peut se connecter : tout le monde avant, certains groupes maintenant.', vars);
    case 'admin_group':
      if (policy_now === 'none') return t('{by} a retiré le groupe qui administrait le serveur : plus aucun groupe de l’annuaire ne l’administre.', vars);
      return policy_was === 'none'
        ? t('{by} a désigné un groupe de l’annuaire pour administrer le serveur.', vars)
        : t('{by} a changé le groupe qui administre le serveur : c’est désormais un autre.', vars);
    case 'team_settings':
      if (policy_was === policy_now) return t('{by} a changé les réglages d’équipe envoyés aux applications.', vars);
      return policy_now === 'some'
        ? t('{by} a ajouté des réglages d’équipe, désormais envoyés aux applications.', vars)
        : t('{by} a retiré les réglages d’équipe : le serveur n’en envoie plus.', vars);
    case 'project_creators':
      if (policy_was === policy_now) return t('{by} a changé la liste des groupes qui peuvent créer des projets.', vars);
      return t('{by} a changé qui peut créer des projets : {was} avant, {now} maintenant.', { by, was: creators(policy_was), now: creators(policy_now) });
    case 'audit_retention_days':
      return t('{by} a changé la durée de conservation du journal, en jours : {was} avant, {now} maintenant.', vars);
    case 'sign_in_days':
      return t('{by} a changé la durée d’une connexion, en jours : {was} avant, {now} maintenant.', vars);
    case 'max_file_bytes':
      return t('{by} a changé la taille maximale d’un fichier partagé, en octets : {was} avant, {now} maintenant.', vars);
    case 'max_project_bytes':
      return t('{by} a changé la limite d’un projet : {was} avant, {now} maintenant.', { by, was: limit(policy_was), now: limit(policy_now) });
    case 'max_person_bytes':
      return t('{by} a changé la limite d’une personne : {was} avant, {now} maintenant.', { by, was: limit(policy_was), now: limit(policy_now) });
    case 'max_server_bytes':
      return t('{by} a changé la limite du serveur : {was} avant, {now} maintenant.', { by, was: limit(policy_was), now: limit(policy_now) });
    default:
      return t('{by} a changé la configuration.', vars);
  }
}

/** What an event came through. */
export function through(via: string): string {
  switch (via) {
    case 'app':
      return t('Par l’application');
    case 'web':
      return t('Par ces pages');
    case 'mcp':
      return t('Par un assistant IA (MCP)');
    case 'ai':
      return t('Par l’IA de l’entreprise');
    default:
      return t('Sur la machine du serveur');
  }
}

/** One event, as a sentence. */
export const sentence = (event: LogEvent): string => opening(said(event));

function said(event: LogEvent): string {
  const by = event.by ? called(event.by) : event.interface === 'admin' ? t('L’opérateur') : t('Le serveur');
  const person = event.person ? called(event.person) : '';
  const role = event.role ? roleName(event.role) : '';
  const self = !event.person || event.by?.id === event.person.id;
  const vars = { by, person, role };
  const group = event.group ? called(event.group) : '';
  switch (event.action) {
    case 'signed_in':
      return t('Connexion de {by}.', vars);
    case 'signed_out':
      return self ? t('Déconnexion de {by}.', vars) : t('{by} a déconnecté un navigateur de {person}.', vars);
    case 'token_reused':
      return t('Un ancien accès de {by} a été présenté une seconde fois : l’appareil a été déconnecté.', vars);
    case 'code_reused':
      return t('Un code de connexion de {by} a servi deux fois : ce qu’il avait ouvert a été fermé.', vars);
    case 'device_revoked':
      return self ? t('{by} a déconnecté un de ses appareils.', vars) : t('{by} a déconnecté un appareil de {person}.', vars);
    case 'sign_in_ended':
      return t('L’annuaire ne confirme plus {by} : l’appareil ou le navigateur a été déconnecté.', vars);
    case 'account_closed':
      return t('{by} a fermé le compte de {person}.', vars);
    case 'account_reopened':
      return t('{by} a rouvert le compte de {person}.', vars);
    case 'person_erased':
      return t('{by} a effacé le nom et l’adresse d’une personne : {person}.', vars);
    case 'administrator_bootstrapped':
      return t('{by} a donné le rôle d’administrateur à {person}.', vars);
    case 'administrator_granted_by_group':
      return t('{person} a reçu le rôle d’administrateur par un groupe de l’annuaire.', vars);
    case 'administrator_removed_by_group':
      return t('{person} a perdu le rôle d’administrateur avec son groupe de l’annuaire.', vars);
    case 'project_created':
      return t('{by} a créé le projet.', vars);
    case 'project_renamed':
      return t('{by} a renommé le projet.', vars);
    case 'project_archived':
      return t('{by} a archivé le projet.', vars);
    case 'project_reopened':
      return t('{by} a rouvert le projet.', vars);
    case 'project_deleted':
      return t('{by} a supprimé le projet.', vars);
    case 'role_removed':
      return self ? t('{by} a quitté le projet.', vars) : t('{by} a retiré {person} du projet.', vars);
    case 'meeting_shared':
      return t('{by} a partagé une réunion.', vars);
    case 'meeting_updated':
      return t('{by} a mis à jour une réunion partagée.', vars);
    case 'meeting_unchanged':
      return t('{by} a partagé à nouveau une réunion, sans changement.', vars);
    case 'meeting_withdrawn':
      return t('{by} a retiré une réunion de son partage.', vars);
    case 'meeting_removed':
      return t('{by} a retiré une réunion partagée par {person}.', vars);
    case 'meeting_moved_out':
      return self ? t('{by} a déplacé une réunion vers un autre projet.', vars) : t('{by} a déplacé vers un autre projet une réunion partagée par {person}.', vars);
    case 'meeting_moved_in':
      return self ? t('{by} a déplacé une réunion d’un autre projet vers celui-ci.', vars) : t('{by} a déplacé d’un autre projet vers celui-ci une réunion partagée par {person}.', vars);
    case 'meeting_linked':
      return t('Le serveur a lié deux réunions qui ont eu lieu en même temps, après une action de {by}.', vars);
    case 'meeting_link_ended':
      return t('Le serveur a défait le lien entre deux réunions, après une action de {by} : leurs heures ne se recouvrent plus assez, ou l’une des deux en avait plus de 100.', vars);
    case 'meeting_linked_by_hand':
      return t('{by} a dit que deux réunions sont la même.', vars);
    case 'meeting_unlinked':
      return t('{by} a dit que deux réunions ne sont pas la même.', vars);
    case 'template_taken':
      return t('{by} a envoyé le modèle du projet, avec son contexte.', vars);
    case 'template_fetched':
      return t('L’application de {by} a reçu le modèle du projet.', vars);
    case 'file_fetched':
      return t('L’application de {by} a reçu une réunion.', vars);
    case 'everything_exported':
      return t('{by} a exporté tout ce qui était partagé sur le serveur.', vars);
    case 'backup_made':
      return t('{by} a fait une sauvegarde de tout ce que le serveur garde.', vars);
    case 'events_deleted':
      return t('Les événements jusqu’au numéro {number} ont été effacés, leur durée de conservation passée.', { number: event.deleted_up_to ?? '' });
    case 'restored':
      return t('Les données ont été remises depuis une sauvegarde du {date}.', { date: event.backup_at ? moment(event.backup_at) : '' });
    case 'person_looked_up':
      return t('{by} a demandé tout ce qu’a fait {person}.', vars);
    case 'policy_changed':
      return policy(by, event);
    case 'audit_exported':
      return t('{by} a téléchargé le journal.', vars);
    case 'group_added':
      return t('{by} a ajouté le groupe {group} de l’annuaire.', { by, group });
    case 'group_renamed':
      return t('{by} a renommé le groupe {group}.', { by, group });
    case 'group_removed':
      return t('{by} a retiré le groupe {group} de la liste.', { by, group });
    default:
      return roleSentence(event, vars, self) ?? groupSentence(event, { ...vars, group }) ?? UNKNOWN();
  }
}

/**
 * The days chosen, from the first to the last included, as the server takes them: milliseconds, the
 * end excluded. A day is one of the browser's time zone, and lasts what it lasts there.
 */
export function dayBounds(from: string, until: string): { from?: string; until?: string } {
  const midnight = (date: string, days: number) => {
    const [year, month, day] = date.split('-').map(Number);
    const at = new Date(2000, 0, 1);
    at.setFullYear(year, month - 1, day + days);
    at.setHours(0, 0, 0, 0);
    return String(Math.max(0, at.getTime()));
  };
  return { ...(from && { from: midnight(from, 0) }), ...(until && { until: midnight(until, 1) }) };
}

/** Why the server sent a refused download of the log back to the pages (`?download=…`). */
export function refusedDownload(search: string, own = false): string | null {
  const why = new URLSearchParams(search).get('download');
  if (why === 'busy' && own)
    return t('Le fichier n’a pas été téléchargé : un de vos téléchargements est déjà en cours, ou plusieurs autres personnes téléchargent le leur. Réessayez dans une minute.');
  if (why === 'busy') return t('Le fichier n’a pas été téléchargé : deux téléchargements du journal sont déjà en cours. Réessayez dans une minute.');
  if (why === 'limit') return t('Le fichier n’a pas été téléchargé : vous avez fait trop de demandes en une minute. Réessayez dans une minute.');
  if (why === 'signed-out') return t('Le fichier n’a pas été téléchargé : votre connexion avait pris fin.');
  if (why === 'failed') return t('Le fichier n’a pas été téléchargé. Réessayez.');
  return null;
}
