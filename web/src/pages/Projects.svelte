<script lang="ts">
  import Dialog from '../components/Dialog.svelte';
  import Problem from '../components/Problem.svelte';
  import Icon from '../from-app/Icon.svelte';
  import { locale, t, tn } from '../from-app/i18n.svelte';
  import { change } from '../lib/api';
  import { until } from '../lib/dates';
  import type { Failure } from '../lib/failure';
  import { matches } from '../lib/filter';
  import { roleName, type Role } from '../lib/projects';
  import { Remote } from '../lib/remote.svelte';
  import { arrival, navigate } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';

  interface Listed {
    id: string;
    name: string;
    role: Role;
    archived: boolean;
    /** When one stops being a member, if nothing changes. */
    ends_at: string | null;
  }

  const list = new Remote<{ projects: Listed[] }>('/web/api/projects');
  let typed = $state('');
  let shown = $state(100);
  // By name: the order of the answer means nothing to a person.
  const sorted = $derived([...(list.data?.projects ?? [])].sort((a, b) => a.name.localeCompare(b.name, locale())));
  const found = $derived(sorted.filter((p) => matches(typed, p.name)));

  let creating = $state(false);
  let name = $state('');
  let failure = $state<Failure | null>(null);

  async function createIt() {
    if (!name.trim()) return;
    const answer = await change<Listed>('POST', '/web/api/projects', { name: name.trim() });
    if (answer.ok) navigate(`/projects/${answer.data.id}`);
    else failure = answer.failure;
  }

  function open() {
    [creating, name, failure] = [true, '', null];
  }
</script>

<svelte:head><title>{t('Mes projets')} · {session.server || 'Khairan'}</title></svelte:head>

<div class="page-head">
  <h1 tabindex="-1" {@attach arrival}>{t('Mes projets')}</h1>
  {#if session.me?.can_create_projects}
    <button type="button" class="btn primary" onclick={open}><Icon name="plus" /> {t('Nouveau projet')}</button>
  {/if}
</div>
<p class="lead">{t('Un projet réunit des comptes rendus et les personnes qui peuvent les lire. Les réunions se partagent depuis l’application Khairan.')}</p>

{#if list.failure}<Problem failure={list.failure} retry={() => list.load()} />{/if}
{#if list.data === null}
  {#if !list.failure}<p class="quiet section" role="status">{t('Chargement…')}</p>{/if}
{:else if list.data.projects.length === 0}
  <p class="empty">
    {t('Vous n’êtes membre d’aucun projet pour l’instant.')}<br />
    {session.me?.can_create_projects
      ? t('Créez-en un, ou demandez au propriétaire d’un projet de vous ajouter.')
      : t('Demandez au propriétaire d’un projet de vous ajouter.')}
  </p>
{:else}
  {#if list.data.projects.length > 8}
    <div class="filter">
      <input class="input" type="search" aria-label={t('Filtrer les projets')} placeholder={t('Filtrer les projets')} bind:value={typed} oninput={() => (shown = 100)} />
      <span class="quiet" role="status">{tn(found.length, '{n} projet', '{n} projets')}</span>
    </div>
  {/if}
  {#if found.length === 0}
    <p class="empty">{t('Aucun projet ne porte ce nom.')}</p>
  {:else}
    <ul class="rows">
      {#each found.slice(0, shown) as project (project.id)}
        <li class="to-link">
          <a class="whole" href="/projects/{project.id}">
            <Icon name="project" size={18} />
            <span class="what">
              <span class="title-line">
                <bdi class="name" title={project.name}>{project.name}</bdi>
                {#if project.archived}<span class="badge warn">{t('Archivé')}</span>{/if}
              </span>
              <span class="meta">
                {t('Votre rôle : {role}', { role: roleName(project.role) })}
                {#if project.ends_at}· {t('Jusqu’au {date}', { date: until(project.ends_at) })}{/if}
                {#if project.archived}· {t('Se lit comme avant, ne reçoit plus rien de nouveau.')}{/if}
              </span>
            </span>
            <Icon name="chevron" />
          </a>
        </li>
      {/each}
    </ul>
    {#if found.length > shown}
      <button type="button" class="btn more" onclick={() => (shown += 100)}>{t('Afficher la suite')}</button>
    {/if}
  {/if}
{/if}

{#if creating}
  <Dialog title={t('Nouveau projet')} confirm={t('Créer le projet')} {failure} onconfirm={createIt} onclose={() => (creating = false)}>
    <label for="new-name">{t('Nom du projet')}</label>
    <input id="new-name" class="input" bind:value={name} maxlength="120" required autocomplete="off" />
    <p>{t('Vous en serez propriétaire : vous pourrez ensuite y ajouter des personnes.')}</p>
  </Dialog>
{/if}

<style>
  .what {
    display: block;
  }
  .meta {
    display: block;
  }
</style>
