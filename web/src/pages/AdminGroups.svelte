<script lang="ts">
  import AdminHead from '../components/AdminHead.svelte';
  import Dialog from '../components/Dialog.svelte';
  import Problem from '../components/Problem.svelte';
  import { t, tn } from '../from-app/i18n.svelte';
  import { change } from '../lib/api';
  import { explain, type Failure } from '../lib/failure';
  import { announce } from '../lib/notice.svelte';
  import { Remote } from '../lib/remote.svelte';
  import { session } from '../lib/session.svelte';

  interface Group {
    id: string;
    value: string;
    name: string;
    known: number;
    projects: number;
  }

  const list = new Remote<{ groups: Group[] }>('/web/api/admin/groups');

  let value = $state('');
  let name = $state('');
  let addFailure = $state<Failure | null>(null);

  async function add(event: SubmitEvent) {
    event.preventDefault();
    // The value is sent as typed: the provider's is compared exactly.
    const answer = await change<{ id: string }>('POST', '/web/api/admin/groups', { value, name });
    if (!answer.ok) return void (addFailure = answer.failure);
    addFailure = null;
    announce(t('Le groupe a été ajouté.'));
    [value, name] = ['', ''];
    await list.load();
  }

  let asked = $state<{ what: 'rename' | 'remove'; group: Group } | null>(null);
  let renamed = $state('');
  let failure = $state<Failure | null>(null);

  function ask(what: 'rename' | 'remove', group: Group) {
    [asked, renamed, failure] = [{ what, group }, group.name, null];
  }

  async function carryOut(withoutOwner = false) {
    if (!asked) return;
    const path = `/web/api/admin/groups/${asked.group.id}`;
    const answer =
      asked.what === 'rename' ? await change('PATCH', path, { name: renamed }) : await change('DELETE', `${path}${withoutOwner ? '?leave_without_owner=true' : ''}`);
    if (!answer.ok) return void (failure = answer.failure);
    announce(asked.what === 'rename' ? t('Le groupe a été renommé.') : t('Le groupe a été retiré de la liste.'));
    await list.load();
    asked = null;
  }
</script>

<svelte:head><title>{t('Groupes')} · {t('Administration')} · {session.server || 'Khairan'}</title></svelte:head>

<AdminHead title={t('Groupes')} here="groups" />

<section class="section" aria-labelledby="add">
  <h2 id="add">{t('Ajouter un groupe de l’annuaire')}</h2>
  <p>{t('Seuls les groupes ajoutés ici peuvent recevoir un rôle dans un projet. Le serveur ne garde rien des autres.')}</p>
  <p>{t('La valeur est comparée exactement à ce que l’annuaire envoie : un nom, ou un identifiant (c’est le cas de Microsoft Entra ID sans réglage particulier).')}</p>
  <form class="form" onsubmit={add}>
    <input class="input" aria-label={t('Valeur envoyée par l’annuaire')} placeholder={t('Valeur envoyée par l’annuaire')} bind:value maxlength="256" required autocomplete="off" spellcheck="false" />
    <input class="input" aria-label={t('Nom affiché')} placeholder={t('Nom affiché')} bind:value={name} maxlength="120" required autocomplete="off" />
    <button type="submit" class="btn">{t('Ajouter le groupe')}</button>
  </form>
  {#if addFailure && addFailure.kind !== 'signed-out'}
    <p class="problem" role="alert">{addFailure.kind === 'conflict' ? t('Cette valeur est déjà dans la liste, ou la liste est pleine.') : explain(addFailure)}</p>
  {/if}
</section>

{#if list.failure}<Problem failure={list.failure} retry={() => list.load()} />{/if}
{#if list.data === null}
  {#if !list.failure}<p class="quiet section" role="status">{t('Chargement…')}</p>{/if}
{:else if list.data.groups.length === 0}
  <p class="empty">{t('Aucun groupe n’a encore été ajouté.')}</p>
{:else}
  <ul class="rows">
    {#each list.data.groups as group (group.id)}
      <li>
        <div class="what">
          <bdi class="name" title={group.name}>{group.name}</bdi>
          <div class="meta">
            <bdi>{group.value}</bdi> · {tn(group.known, '{n} personne connue', '{n} personnes connues')} · {tn(group.projects, '{n} projet', '{n} projets')}
          </div>
          {#if group.known === 0}
            <div class="meta">{t('Personne de ce groupe n’est revenu depuis son ajout, ou la valeur n’est pas celle que l’annuaire envoie.')}</div>
          {/if}
        </div>
        <div class="does">
          <button type="button" class="btn sm" aria-label={t('Renommer {name}', { name: group.name })} onclick={() => ask('rename', group)}>{t('Renommer')}</button>
          <button type="button" class="btn sm danger" aria-label={t('Retirer {name}', { name: group.name })} onclick={() => ask('remove', group)}>{t('Retirer')}</button>
        </div>
      </li>
    {/each}
  </ul>
{/if}

{#if asked?.what === 'rename'}
  <Dialog title={t('Renommer {name}', { name: asked.group.name })} confirm={t('Enregistrer')} {failure} onconfirm={() => carryOut()} onclose={() => (asked = null)}>
    <input class="input" aria-label={t('Nom affiché')} bind:value={renamed} maxlength="120" required autocomplete="off" />
  </Dialog>
{:else if asked}
  <Dialog title={t('Retirer {name} de la liste ?', { name: asked.group.name })} confirm={t('Retirer de la liste')} danger {failure} onconfirm={() => carryOut()} onclose={() => (asked = null)}>
    <p>
      {asked.group.projects === 0
        ? t('Ce groupe n’a de rôle dans aucun projet.')
        : tn(asked.group.projects, 'Ce groupe perd son rôle dans {n} projet.', 'Ce groupe perd son rôle dans {n} projets.')}
    </p>
    <p>{t('Les personnes qui ne tiennent leur rôle que de lui ne verront plus ces projets.')}</p>
    {#snippet instead()}
      {#if failure?.kind === 'last-owner'}
        <button type="button" class="btn danger" onclick={() => carryOut(true)}>{t('Retirer quand même')}</button>
      {/if}
    {/snippet}
  </Dialog>
{/if}

<style>
  .what {
    overflow-wrap: anywhere;
  }
</style>
