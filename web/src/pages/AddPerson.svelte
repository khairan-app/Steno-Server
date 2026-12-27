<script lang="ts">
  import Dialog from '../components/Dialog.svelte';
  import EndChoice from '../components/EndChoice.svelte';
  import RoleChoice from '../components/RoleChoice.svelte';
  import { t } from '../from-app/i18n.svelte';
  import { change, get } from '../lib/api';
  import { endOf, endsAsked, type End } from '../lib/ends';
  import { explain, type Failure } from '../lib/failure';
  import { announce } from '../lib/notice.svelte';
  import { roleName, type Project, type Role } from '../lib/projects';

  let { base, project, added }: { base: string; project: Project; added: () => Promise<void> } = $props();

  interface Found {
    id: string;
    name: string;
    email: string | null;
  }

  let typed = $state('');
  let found = $state<Found[] | null>(null);
  let searching = $state(false);
  let short = $state(false);
  let searchFailure = $state<Failure | null>(null);

  let chosen = $state<Found | null>(null);
  let role = $state<Role>('reader');
  let end = $state<End>(endOf(null));
  let failure = $state<Failure | null>(null);

  // A search is sent when asked for, not at each letter: the server counts them.
  async function search(event: SubmitEvent) {
    event.preventDefault();
    const q = typed.trim();
    short = [...q].length < 3;
    searchFailure = null;
    if (short) return void (found = null);
    searching = true;
    const answer = await get<{ people: Found[] }>(`/web/api/people?project=${project.id}&q=${encodeURIComponent(q)}`);
    searching = false;
    if (answer.ok) found = answer.data.people;
    else searchFailure = answer.failure;
  }

  async function add() {
    if (!chosen) return;
    const answer = await change('PUT', `${base}/members/${chosen.id}`, { role, ...endsAsked(end, role) });
    if (!answer.ok) return void (failure = answer.failure);
    announce(t('Ajout fait : {name}, rôle {role}.', { name: chosen.name, role: roleName(role) }));
    chosen = null;
    await added();
  }

  const isMember = (id: string) => project.members.some((m) => m.id === id);
</script>

<section class="section" aria-labelledby="add">
  <h2 id="add">{t('Ajouter une personne')}</h2>
  <p>{t('La recherche porte sur les personnes qui se sont déjà connectées. Un collègue introuvable doit d’abord se connecter une fois à ce serveur.')}</p>
  <form class="form" role="search" onsubmit={search}>
    <input class="input" type="search" aria-label={t('Nom ou adresse de la personne')} placeholder={t('Nom ou adresse de la personne')} bind:value={typed} maxlength="100" autocomplete="off" />
    <button type="submit" class="btn" disabled={searching}>{t('Chercher')}</button>
  </form>
  <div role="status">
    {#if short}
      <p class="quiet">{t('Saisissez au moins 3 caractères.')}</p>
    {:else if searching}
      <p class="quiet">{t('Recherche…')}</p>
    {:else if found?.length === 0}
      <p class="empty">{t('Personne ne correspond. Demandez à votre collègue de se connecter une fois à ce serveur.')}</p>
    {/if}
  </div>
  {#if searchFailure && searchFailure.kind !== 'signed-out'}<p class="problem" role="alert">{explain(searchFailure)}</p>{/if}
  {#if found?.length}
    <ul class="rows">
      {#each found as person (person.id)}
        <li>
          <div class="what">
            <bdi class="name" title={person.name}>{person.name}</bdi>
            <div class="meta">{person.email || t('Sans adresse')}</div>
          </div>
          {#if isMember(person.id)}
            <span class="quiet">{t('Déjà membre')}</span>
          {:else}
            <button type="button" class="btn sm" aria-label={t('Ajouter {name}', { name: person.name })} onclick={() => ((chosen = person), (role = 'reader'), (end = endOf(null)), (failure = null))}>{t('Ajouter')}</button>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</section>

{#if chosen}
  <Dialog title={t('Ajouter {name}', { name: chosen.name })} confirm={t('Ajouter au projet')} {failure} onconfirm={add} onclose={() => (chosen = null)}>
    <RoleChoice bind:role />
    <EndChoice bind:end {role} />
  </Dialog>
{/if}

<style>
  [role='status'] p:not(.empty) {
    margin: 8px 0 0;
  }
</style>
