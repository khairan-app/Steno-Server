// The rules the server runs with, in sentences, each with the key of the configuration that sets it.

import { t, tn } from '../from-app/i18n.svelte';
import { size as readable } from './size';

export interface ServerRules {
  transcripts_allowed: boolean;
  min_sync_interval_s: number;
  project_creators: 'everyone' | 'administrators' | 'some_groups';
  allowed_groups: 'everyone' | 'some_groups';
  admin_group: 'none' | 'one_group';
  sign_in_days: number;
  audit_retention_days: number;
  max_file_bytes: number;
  max_project_bytes: number | null;
  max_person_bytes: number | null;
  max_server_bytes: number | null;
  old_after_days: number | null;
  team_settings: { text: string; left_out: string[] } | null;
}

export const RULES: { name: keyof ServerRules; key: string }[] = [
  { name: 'allowed_groups', key: 'access.allowed_groups' },
  { name: 'admin_group', key: 'access.admin_group' },
  { name: 'project_creators', key: 'access.project_creators' },
  { name: 'sign_in_days', key: 'access.sign_in_days' },
  { name: 'transcripts_allowed', key: 'policy.transcripts_allowed' },
  { name: 'min_sync_interval_s', key: 'policy.min_sync_interval_s' },
  { name: 'max_file_bytes', key: 'policy.max_file_bytes' },
  { name: 'max_project_bytes', key: 'policy.max_project_mb' },
  { name: 'max_person_bytes', key: 'policy.max_person_mb' },
  { name: 'max_server_bytes', key: 'policy.max_server_mb' },
  { name: 'audit_retention_days', key: 'audit_log.retention_days' },
  { name: 'old_after_days', key: 'version.old_after_days' },
  { name: 'team_settings', key: 'policy.team_settings_file' },
];

function every(seconds: number): string {
  if (seconds % 3600 === 0) return tn(seconds / 3600, '{n} heure', '{n} heures');
  if (seconds % 60 === 0) return tn(seconds / 60, '{n} minute', '{n} minutes');
  return tn(seconds, '{n} seconde', '{n} secondes');
}

// Exact: a file's largest size is said in the unit that says it whole.
const size = (bytes: number) =>
  bytes % 1_048_576 === 0 ? t('{n} Mo', { n: bytes / 1_048_576 }) : tn(bytes, '{n} octet', '{n} octets');

/** The sentence of one rule; nothing for a name this page does not know. */
export function ruleSentence(name: string, rules: ServerRules): string | null {
  switch (name) {
    case 'allowed_groups':
      return rules.allowed_groups === 'everyone'
        ? t('Toute personne que le fournisseur d’identité de l’entreprise connaît peut se connecter.')
        : t('Seuls les membres de certains groupes de l’annuaire peuvent se connecter.');
    case 'admin_group':
      return rules.admin_group === 'none'
        ? t('Aucun groupe de l’annuaire n’administre ce serveur : l’opérateur du serveur nomme les administrateurs.')
        : t('Les membres d’un groupe de l’annuaire administrent ce serveur.');
    case 'project_creators':
      return {
        everyone: t('Toute personne connectée peut créer un projet.'),
        administrators: t('Seuls les administrateurs peuvent créer un projet.'),
        some_groups: t('Les administrateurs et les membres de certains groupes de l’annuaire peuvent créer un projet.'),
      }[rules.project_creators];
    case 'sign_in_days':
      return tn(rules.sign_in_days, 'L’application Khairan reste connectée {n} jour au plus, puis il faut se reconnecter.', 'L’application Khairan reste connectée {n} jours au plus, puis il faut se reconnecter.');
    case 'transcripts_allowed':
      return rules.transcripts_allowed
        ? t('La transcription d’une réunion peut être partagée, quand la personne qui partage la coche.')
        : t('Les transcriptions ne se partagent pas : seuls le résumé, les décisions et les actions d’une réunion.');
    case 'min_sync_interval_s':
      return t('Une application attend au moins {duration} entre deux synchronisations automatiques.', {
        duration: every(rules.min_sync_interval_s),
      });
    case 'max_file_bytes':
      return t('Une réunion partagée pèse {size} au plus.', { size: size(rules.max_file_bytes) });
    case 'max_project_bytes':
      return rules.max_project_bytes === null
        ? t('Aucune limite ne borne ce qu’un projet contient.')
        : t('Les réunions partagées d’un projet occupent {size} au plus.', { size: readable(rules.max_project_bytes) });
    case 'max_person_bytes':
      return rules.max_person_bytes === null
        ? t('Aucune limite ne borne ce qu’une personne partage.')
        : t('Les réunions qu’une personne partage, tous projets confondus, occupent {size} au plus.', { size: readable(rules.max_person_bytes) });
    case 'max_server_bytes':
      return rules.max_server_bytes === null
        ? t('Aucune limite ne borne ce que le serveur garde : seule la place libre sur son disque compte.')
        : t('Toutes les réunions partagées sur ce serveur occupent {size} au plus.', { size: readable(rules.max_server_bytes) });
    case 'audit_retention_days':
      return tn(rules.audit_retention_days, 'Le journal est gardé {n} jour, puis ses événements plus anciens sont supprimés.', 'Le journal est gardé {n} jours, puis ses événements plus anciens sont supprimés.');
    case 'old_after_days':
      return rules.old_after_days === null
        ? t('Personne n’est prévenu de l’âge de la version du serveur.')
        : tn(rules.old_after_days, 'Les administrateurs sont prévenus quand la version du serveur a plus de {n} jour.', 'Les administrateurs sont prévenus quand la version du serveur a plus de {n} jours.');
    case 'team_settings':
      return rules.team_settings === null
        ? t('Aucun réglage d’équipe n’est envoyé aux applications.')
        : t('Les applications reçoivent les réglages d’équipe ci-dessous.');
    default:
      return null;
  }
}
