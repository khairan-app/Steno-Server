<script lang="ts">
  // Deleting a project: what goes and what stays is said, and its name is typed.
  import { t, tn } from '../from-app/i18n.svelte';
  import { change } from '../lib/api';
  import type { Failure } from '../lib/failure';
  import { announce } from '../lib/notice.svelte';
  import { sameName } from '../lib/projects';
  import Dialog from './Dialog.svelte';

  let {
    name,
    path,
    meetings,
    deleted,
    refused,
    onclose,
  }: {
    name: string;
    /** The route that deletes it: its owner's, or the administrator's. */
    path: string;
    /** How many meetings it holds, where the page knows. */
    meetings?: number;
    deleted: () => void | Promise<void>;
    /** Something changed meanwhile: the page reads again. */
    refused?: () => void;
    onclose: () => void;
  } = $props();

  let typed = $state('');
  let failure = $state<Failure | null>(null);

  async function confirm() {
    const answer = await change('DELETE', path);
    if (!answer.ok) {
      failure = answer.failure;
      return refused?.();
    }
    announce(t('Le projet a été supprimé.'));
    await deleted();
  }
</script>

<Dialog
  title={t('Supprimer « {project} » ?', { project: name })}
  confirm={t('Supprimer définitivement')}
  danger
  ready={sameName(typed, name) && failure?.kind !== 'has-owner'}
  {failure}
  onconfirm={confirm}
  {onclose}
>
  <p>
    {t('Le projet disparaît du serveur avec ses réunions partagées, la liste de ses membres et son historique.')}
    {#if meetings !== undefined}{tn(meetings, 'Il contient {n} réunion.', 'Il contient {n} réunions.')}{/if}
  </p>
  <p>{t('Les personnes qui ont partagé des réunions gardent les leurs sur leur ordinateur. Les copies que les autres ont récupérées sont supprimées à leur prochaine synchronisation. Ce qui a déjà été exporté n’est pas repris.')}</p>
  <p><strong>{t('Rien ne permet de revenir en arrière, sauf la restauration d’une sauvegarde du serveur.')}</strong></p>
  <label for="typed-name">{t('Pour confirmer, saisissez le nom du projet')}</label>
  <input id="typed-name" class="input" bind:value={typed} autocomplete="off" spellcheck="false" />
</Dialog>
