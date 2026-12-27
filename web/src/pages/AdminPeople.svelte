<script lang="ts">
  import AccessList from '../components/AccessList.svelte';
  import AdminHead from '../components/AdminHead.svelte';
  import Dialog from '../components/Dialog.svelte';
  import FormerMember from '../components/FormerMember.svelte';
  import Problem from '../components/Problem.svelte';
  import { tick } from 'svelte';
  import { t, tn } from '../from-app/i18n.svelte';
  import { change } from '../lib/api';
  import type { Failure } from '../lib/failure';
  import { matches } from '../lib/filter';
  import { lookup } from '../lib/lookup.svelte';
  import { announce } from '../lib/notice.svelte';
  import { about, connected, isConnected, ordered, type Order, type Person } from '../lib/people';
  import { nameOf } from '../lib/projects';
  import { Remote } from '../lib/remote.svelte';
  import { navigate } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';

  const list = new Remote<{ people: Person[] }>('/web/api/admin/people');
  let typed = $state('');
  let shown = $state(100);
  let order = $state<Order>('name');
  let opened = $state<Record<string, boolean>>({});
  const found = $derived(ordered((list.data?.people ?? []).filter((p) => matches(typed, nameOf(p), p.email)), order));

  type What = 'close' | 'reopen' | 'revoke-devices';
  let asked = $state<{ what: What; person: Person } | null>(null);
  let failure = $state<Failure | null>(null);

  async function carryOut() {
    if (!asked) return;
    const answer = await change('POST', `/web/api/admin/people/${asked.person.id}/${asked.what}`, {});
    if (!answer.ok) return void (failure = answer.failure);
    const done = {
      close: t('Le compte a été fermé.'),
      reopen: t('Le compte a été rouvert.'),
      'revoke-devices': t('Les appareils et navigateurs ont été déconnectés.'),
    };
    announce(done[asked.what]);
    await list.load();
    const { what, person } = asked;
    asked = null;
    // The button that asked is gone with what it ended: back on the line.
    if (what !== 'reopen') await focusLine(person);
  }

  async function focusLine({ id }: Person) {
    await tick();
    // A frame later: WebKit may refuse the focus just after a dialog, and this is the last word on it.
    requestAnimationFrame(() => document.getElementById(`person-${id}`)?.focus());
  }

  let leaver = $state<{ what: 'erase' | 'withdraw'; person: Person } | null>(null);

  /** The button that asked to erase is gone with the name: back on the line. */
  async function done() {
    if (!leaver) return;
    const { what, person } = leaver;
    await list.load();
    leaver = null;
    if (what === 'erase') await focusLine(person);
  }

  /** The log's page asks before it shows them. */
  function actionsOf({ id, name }: Person) {
    lookup.person = { id, name };
    navigate('/admin/log');
  }

  function ask(what: What, person: Person) {
    [asked, failure] = [{ what, person }, null];
  }
</script>

<svelte:head><title>{t('Personnes')} · {t('Administration')} · {session.server || 'Khairan'}</title></svelte:head>

<AdminHead title={t('Personnes')} here="people" />

{#if list.failure}<Problem failure={list.failure} retry={() => list.load()} />{/if}
{#if list.data === null}
  {#if !list.failure}<p class="quiet section" role="status">{t('Chargement…')}</p>{/if}
{:else}
  <div class="filter">
    <input class="input" type="search" aria-label={t('Filtrer les personnes')} placeholder={t('Filtrer les personnes')} bind:value={typed} oninput={() => (shown = 100)} />
    <label class="sort">
      {t('Tri')}
      <select class="input" bind:value={order} onchange={() => (shown = 100)}>
        <option value="name">{t('Par nom')}</option>
        <option value="oldest">{t('Connexion la plus ancienne d’abord')}</option>
        <option value="connected">{t('Connectés d’abord')}</option>
      </select>
    </label>
    <span class="quiet" role="status">{tn(found.length, '{n} personne', '{n} personnes')}</span>
  </div>
  {#if found.length === 0}
    <p class="empty">{t('Personne ne correspond.')}</p>
  {:else}
    <ul class="rows">
      {#each found.slice(0, shown) as person (person.id)}
        {const name = $derived(nameOf(person))}
        <li id="person-{person.id}" tabindex="-1">
          <div class="what">
            <span class="title-line">
              <bdi class="name" title={name}>{name}</bdi>
              {#if person.id === session.me?.id}<span class="badge">{t('Vous')}</span>{/if}
              {#if person.role === 'admin'}<span class="badge">{t('Administrateur')}</span>{/if}
              {#if person.closed}<span class="badge warn">{t('Compte fermé')}</span>{/if}
            </span>
            <div class="meta">{person.name === null ? person.id : person.email || t('Sans adresse')}</div>
            {#if person.name !== null}<div class="meta about">{about(person)}</div>{/if}
          </div>
          <div class="does">
            {#if person.name !== null}
              <button type="button" class="btn sm" aria-label={t('Projets lisibles par {name}', { name })} aria-expanded={!!opened[person.id]} onclick={() => (opened[person.id] = !opened[person.id])}>{t('Projets lisibles')}</button>
              <button type="button" class="btn sm" aria-label={t('Ses actions : {name}', { name })} onclick={() => actionsOf(person)}>{t('Ses actions')}</button>
              {#if person.closed}
                <button type="button" class="btn sm" aria-label={t('Rouvrir le compte de {name}', { name })} onclick={() => ask('reopen', person)}>{t('Rouvrir le compte')}</button>
                <button type="button" class="btn sm danger" aria-label={t('Effacer son nom : {name}', { name })} onclick={() => (leaver = { what: 'erase', person })}>{t('Effacer son nom…')}</button>
              {:else if person.id !== session.me?.id}
                {#if isConnected(person)}
                  <button type="button" class="btn sm" aria-label={t('Déconnecter les appareils de {name}', { name })} onclick={() => ask('revoke-devices', person)}>{t('Déconnecter les appareils')}</button>
                {/if}
                <button type="button" class="btn sm danger" aria-label={t('Fermer le compte de {name}', { name })} onclick={() => ask('close', person)}>{t('Fermer le compte')}</button>
              {/if}
            {/if}
            {#if person.closed}
              <button type="button" class="btn sm danger" aria-label={t('Retirer tout ce que cette personne a partagé : {name}', { name })} onclick={() => (leaver = { what: 'withdraw', person })}>{t('Retirer tout ce que cette personne a partagé…')}</button>
            {/if}
          </div>
          {#if opened[person.id]}<AccessList path="/web/api/admin/people/{person.id}/access" />{/if}
        </li>
      {/each}
    </ul>
    {#if found.length > shown}
      <button type="button" class="btn more" onclick={() => (shown += 100)}>{t('Afficher la suite')}</button>
    {/if}
  {/if}
{/if}

{#if asked}
  {const { what, person } = $derived(asked)}
  {const name = $derived(nameOf(person))}
  <Dialog
    title={what === 'close'
      ? t('Fermer le compte de {name} ?', { name })
      : what === 'reopen'
        ? t('Rouvrir le compte de {name} ?', { name })
        : t('Déconnecter les appareils de {name} ?', { name })}
    confirm={what === 'close' ? t('Fermer le compte') : what === 'reopen' ? t('Rouvrir le compte') : t('Déconnecter')}
    danger={what !== 'reopen'}
    {failure}
    onconfirm={carryOut}
    onclose={() => (asked = null)}
  >
    {#if what === 'close'}
      <p>{t('Cette personne ne pourra plus se connecter. Son application Khairan supprimera les copies reçues de ce serveur.')}</p>
      <p>{t('Les réunions qu’elle a partagées restent dans leurs projets. Un administrateur peut rouvrir le compte.')}</p>
    {:else if what === 'reopen'}
      <p>
        {t('Cette personne pourra de nouveau se connecter, si l’annuaire de l’entreprise l’accepte.')}
        {person.projects === 0 ? t('Elle n’a de rôle sur aucun projet.') : tn(person.projects, 'Elle retrouvera son rôle sur {n} projet.', 'Elle retrouvera ses rôles sur {n} projets.')}
      </p>
      <p>{t('Ses anciens appareils et navigateurs restent déconnectés.')}</p>
      {#if person.role === 'admin'}
        <p>{t('Cette page ne rend pas le rôle d’administrateur : il revient avec le groupe de l’annuaire, ou l’opérateur du serveur le redonne.')}</p>
      {/if}
    {:else}
      <p>{t('Seront déconnectés : {list}.', { list: connected(person) })}</p>
      <p>{t('Ses applications et ses navigateurs devront se connecter à nouveau. Rien n’est supprimé sur ses ordinateurs.')}</p>
    {/if}
  </Dialog>
{/if}

{#if leaver}
  <FormerMember what={leaver.what} id={leaver.person.id} name={leaver.person.name} {done} onclose={() => (leaver = null)} />
{/if}
