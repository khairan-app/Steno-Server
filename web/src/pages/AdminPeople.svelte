<script lang="ts">
  import AdminHead from '../components/AdminHead.svelte';
  import Dialog from '../components/Dialog.svelte';
  import Problem from '../components/Problem.svelte';
  import { t, tn } from '../from-app/i18n.svelte';
  import { change } from '../lib/api';
  import type { Failure } from '../lib/failure';
  import { matches } from '../lib/filter';
  import { announce } from '../lib/notice.svelte';
  import { Remote } from '../lib/remote.svelte';
  import { session } from '../lib/session.svelte';

  interface Person {
    id: string;
    name: string;
    email: string | null;
    role: 'member' | 'admin';
    closed: boolean;
  }

  const list = new Remote<{ people: Person[] }>('/web/api/admin/people');
  let typed = $state('');
  let shown = $state(100);
  const found = $derived((list.data?.people ?? []).filter((p) => matches(typed, p.name, p.email)));

  let asked = $state<{ what: 'close' | 'revoke-devices'; person: Person } | null>(null);
  let failure = $state<Failure | null>(null);

  async function carryOut() {
    if (!asked) return;
    const answer = await change('POST', `/web/api/admin/people/${asked.person.id}/${asked.what}`, {});
    if (!answer.ok) return void (failure = answer.failure);
    announce(asked.what === 'close' ? t('Le compte a été fermé.') : t('Les appareils et navigateurs ont été déconnectés.'));
    await list.load();
    asked = null;
  }

  function ask(what: 'close' | 'revoke-devices', person: Person) {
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
    <span class="quiet" role="status">{tn(found.length, '{n} personne', '{n} personnes')}</span>
  </div>
  {#if found.length === 0}
    <p class="empty">{t('Personne ne correspond.')}</p>
  {:else}
    <ul class="rows">
      {#each found.slice(0, shown) as person (person.id)}
        <li>
          <div class="what">
            <span class="title-line">
              <bdi class="name" title={person.name}>{person.name}</bdi>
              {#if person.id === session.me?.id}<span class="badge">{t('Vous')}</span>{/if}
              {#if person.role === 'admin'}<span class="badge">{t('Administrateur')}</span>{/if}
              {#if person.closed}<span class="badge warn">{t('Compte fermé')}</span>{/if}
            </span>
            <div class="meta">{person.email || t('Sans adresse')}</div>
          </div>
          {#if !person.closed && person.id !== session.me?.id}
            <div class="does">
              <button type="button" class="btn sm" aria-label={t('Déconnecter les appareils de {name}', { name: person.name })} onclick={() => ask('revoke-devices', person)}>{t('Déconnecter les appareils')}</button>
              <button type="button" class="btn sm danger" aria-label={t('Fermer le compte de {name}', { name: person.name })} onclick={() => ask('close', person)}>{t('Fermer le compte')}</button>
            </div>
          {/if}
        </li>
      {/each}
    </ul>
    {#if found.length > shown}
      <button type="button" class="btn more" onclick={() => (shown += 100)}>{t('Afficher la suite')}</button>
    {/if}
  {/if}
{/if}

{#if asked}
  {@const closing = asked.what === 'close'}
  <Dialog
    title={closing ? t('Fermer le compte de {name} ?', { name: asked.person.name }) : t('Déconnecter les appareils de {name} ?', { name: asked.person.name })}
    confirm={closing ? t('Fermer le compte') : t('Déconnecter')}
    danger
    {failure}
    onconfirm={carryOut}
    onclose={() => (asked = null)}
  >
    {#if closing}
      <p>{t('Cette personne ne pourra plus se connecter. Son application Khairan supprimera les copies reçues de ce serveur.')}</p>
      <p>{t('Les réunions qu’elle a partagées restent dans leurs projets. Cette page ne permet pas de rouvrir un compte.')}</p>
    {:else}
      <p>{t('Ses applications et ses navigateurs devront se connecter à nouveau. Rien n’est supprimé sur ses ordinateurs.')}</p>
    {/if}
  </Dialog>
{/if}
