// Why the server did not do what was asked, and what to tell the person.

import { t, tn } from '../from-app/i18n.svelte';

export type Failure =
  | { kind: 'signed-out' }
  | { kind: 'forbidden' }
  /** The page is older than the session: its token is another's. */
  | { kind: 'stale' }
  | { kind: 'not-found' }
  | { kind: 'last-owner' }
  | { kind: 'has-owner' }
  | { kind: 'through-group' }
  | { kind: 'archived' }
  | { kind: 'conflict' }
  | { kind: 'rate-limited'; wait: number }
  | { kind: 'failed' };

export function failureOf(status: number, code: string | undefined, retryAfter?: string | null): Failure {
  if (status === 401) return { kind: 'signed-out' };
  if (status === 403) return { kind: code === 'csrf_refused' ? 'stale' : 'forbidden' };
  if (status === 404) return { kind: 'not-found' };
  if (status === 409) {
    if (code === 'last_owner') return { kind: 'last-owner' };
    if (code === 'has_owner') return { kind: 'has-owner' };
    if (code === 'through_group') return { kind: 'through-group' };
    if (code === 'archived') return { kind: 'archived' };
    return { kind: 'conflict' };
  }
  if (status === 429) {
    const wait = Number(retryAfter);
    return { kind: 'rate-limited', wait: Number.isFinite(wait) && wait > 0 ? wait : 60 };
  }
  return { kind: 'failed' };
}

export function explain(failure: Failure): string {
  switch (failure.kind) {
    case 'signed-out':
      return t('Votre connexion a pris fin. Connectez-vous à nouveau, puis recommencez.');
    case 'forbidden':
      return t('Vous n’avez pas, ou plus, le droit de faire cela. Rechargez la page pour voir votre rôle actuel.');
    case 'stale':
      return t('Cette page n’est plus à jour. Rechargez-la, puis recommencez.');
    case 'not-found':
      return t('Ce que vous cherchez n’existe pas, ou vous n’y avez plus accès.');
    case 'last-owner':
      return t('Le projet resterait sans propriétaire. Désignez d’abord un autre propriétaire.');
    case 'has-owner':
      return t('Ce projet a de nouveau un propriétaire : sa suppression revient à cette personne. Rien n’a été supprimé.');
    case 'through-group':
      return t('Ce rôle vient d’un groupe de l’annuaire : il prend fin avec le rôle du groupe dans ce projet, ou quand la personne sort du groupe dans l’annuaire.');
    case 'archived':
      return t('Ce projet est archivé : il ne reçoit plus rien de nouveau.');
    case 'conflict':
      return t('Le serveur refuse ce changement : une limite est atteinte, ou quelque chose a changé entre-temps. Rechargez la page.');
    case 'rate-limited': {
      const minutes = Math.ceil(failure.wait / 60);
      return minutes <= 1
        ? t('Trop de demandes. Patientez une minute, puis réessayez.')
        : tn(minutes, 'Trop de demandes. Patientez {n} minute, puis réessayez.', 'Trop de demandes. Patientez {n} minutes, puis réessayez.');
    }
    case 'failed':
      return t('Le serveur n’a pas répondu comme prévu. Vérifiez votre réseau, puis réessayez.');
  }
}
