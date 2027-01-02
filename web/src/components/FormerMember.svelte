<script lang="ts">
  // Somebody who left: their name erased, or what they shared withdrawn. Neither is undone.
  import { t, tn } from '../from-app/i18n.svelte';
  import { change, get } from '../lib/api';
  import type { Failure } from '../lib/failure';
  import { announce } from '../lib/notice.svelte';
  import { sameName } from '../lib/projects';
  import Dialog from './Dialog.svelte';

  let {
    what,
    id,
    name,
    done,
    onclose,
  }: {
    what: 'erase' | 'withdraw';
    id: string;
    /** `null` once erased: only what was shared is left to withdraw. */
    name: string | null;
    done: () => void | Promise<void>;
    onclose: () => void;
  } = $props();

  const base = $derived(`/web/api/admin/people/${id}`);
  const called = $derived(name ?? t('ancien membre'));
  let typed = $state('');
  let failure = $state<Failure | null>(null);
  /** Numbers only, asked when the question is put. */
  let shared = $state.raw<{ meetings: number; projects: number } | null>(null);

  $effect(() => {
    if (what !== 'withdraw') return;
    void get<{ meetings: number; projects: number }>(`${base}/shared`).then((answer) => {
      if (answer.ok) shared = answer.data;
      else failure = answer.failure;
    });
  });

  async function confirm() {
    if (what === 'erase') {
      const answer = await change('POST', `${base}/erase`, {});
      if (!answer.ok) return void (failure = answer.failure);
      announce(t('Le nom a été effacé.'));
    } else {
      const answer = await change<{ meetings: number }>('POST', `${base}/withdraw`, {});
      if (!answer.ok) return void (failure = answer.failure);
      announce(tn(answer.data.meetings, '{n} réunion retirée.', '{n} réunions retirées.'));
    }
    await done();
  }
</script>

{#snippet left()}
  <p>
    {t('Ce qui reste peut contenir son nom : une réunion partagée par quelqu’un d’autre, le nom d’un projet, ou son modèle (ses réglages et son contexte), que cette personne l’ait envoyé ou non.')}
    {t('Une réunion se corrige ou se retire. Un modèle reste sur le serveur jusqu’à ce qu’un propriétaire en envoie un autre, ou que le projet soit supprimé.')}
  </p>
{/snippet}

<Dialog
  title={what === 'erase'
    ? t('Effacer le nom de {name} ?', { name: called })
    : name === null
      ? t('Retirer tout ce que cette personne a partagé ?')
      : t('Retirer tout ce qu’a partagé {name} ?', { name })}
  confirm={what === 'erase' ? t('Effacer définitivement') : t('Retirer définitivement')}
  danger
  ready={what === 'erase' ? sameName(typed, called) : !!shared?.meetings}
  {failure}
  onconfirm={confirm}
  {onclose}
>
  {#if what === 'erase'}
    <p>{t('Son nom et son adresse sont effacés de son compte. Dans les pages et le journal, « ancien membre » remplace son nom.')}</p>
    <p>{t('Ses rôles, ses groupes et ses abonnements prennent fin : un projet dont cette personne était seule propriétaire reste sans propriétaire. Son compte ne pourra plus être rouvert.')}</p>
    <p>
      {t('Les réunions partagées restent dans leurs projets.')}
      {t('Son nom reste là où il a été écrit, par cette personne ou par quelqu’un d’autre : dans une réunion, dans le nom d’un projet ou dans son modèle (ses réglages et son contexte). Le fichier d’une réunion ou d’un modèle garde aussi un nom d’expéditeur, tel qu’il est écrit dans l’application.')}
      {t('Une réunion se corrige ou se retire. Un modèle reste sur le serveur jusqu’à ce qu’un propriétaire en envoie un autre, ou que le projet soit supprimé.')}
      {t('Les sauvegardes et les exports faits avant gardent aussi son nom.')}
    </p>
    <p><strong>{t('Rien ne permet de revenir en arrière.')}</strong></p>
    <label for="typed-name">{t('Pour confirmer, saisissez le nom de la personne')}</label>
    <input id="typed-name" class="input" bind:value={typed} autocomplete="off" spellcheck="false" />
  {:else}
    {#if shared?.meetings === 0}
      <p role="status">{t('Cette personne n’a plus de réunion partagée sur ce serveur.')}</p>
      {@render left()}
    {:else}
      {#if shared}
        <p role="status">
          {t('À retirer : {meetings}, dans {projects}, projets archivés compris.', {
            meetings: tn(shared.meetings, '{n} réunion', '{n} réunions'),
            projects: tn(shared.projects, '{n} projet', '{n} projets'),
          })}
        </p>
      {:else if !failure}
        <p role="status">{t('Chargement…')}</p>
      {/if}
      <p>{t('Les fichiers sont supprimés tout de suite, et les copies des autres à leur prochaine synchronisation. Les propriétaires le voient dans l’historique de leur projet. Ce qui est déjà dans une sauvegarde ou un export y reste.')}</p>
      {@render left()}
      <p><strong>{t('Rien ne permet de revenir en arrière.')}</strong></p>
    {/if}
  {/if}
</Dialog>
