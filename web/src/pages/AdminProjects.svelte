<script lang="ts">
  import AdminHead from '../components/AdminHead.svelte';
  import DeleteProject from '../components/DeleteProject.svelte';
  import Problem from '../components/Problem.svelte';
  import Icon from '../from-app/Icon.svelte';
  import { t, tn } from '../from-app/i18n.svelte';
  import { matches } from '../lib/filter';
  import { Remote } from '../lib/remote.svelte';
  import { session } from '../lib/session.svelte';
  import { size } from '../lib/size';
  import type { Storage } from '../lib/projects';

  interface Counted {
    id: string;
    name: string;
    members: number;
    owners: number;
    meetings: number;
    archived: boolean;
    storage: Storage | null;
  }

  const list = new Remote<{ projects: Counted[] }>('/web/api/admin/projects');
  let typed = $state('');
  let shown = $state(100);
  const found = $derived((list.data?.projects ?? []).filter((p) => matches(typed, p.name)));

  // Only a project that no owner is left to delete. The server asks again when it deletes.
  let deleting = $state.raw<Counted | null>(null);
</script>

<svelte:head><title>{t('Projets')} · {t('Administration')} · {session.server || 'Khairan'}</title></svelte:head>

<AdminHead title={t('Projets')} here="projects" />

{#if list.failure}<Problem failure={list.failure} retry={() => list.load()} />{/if}
{#if list.data === null}
  {#if !list.failure}<p class="quiet section" role="status">{t('Chargement…')}</p>{/if}
{:else if list.data.projects.length === 0}
  <p class="empty">{t('Aucun projet n’a encore été créé.')}</p>
{:else}
  <div class="filter">
    <input class="input" type="search" aria-label={t('Filtrer les projets')} placeholder={t('Filtrer les projets')} bind:value={typed} oninput={() => (shown = 100)} />
    <span class="quiet" role="status">{tn(found.length, '{n} projet', '{n} projets')}</span>
  </div>
  {#if found.length === 0}
    <p class="empty">{t('Aucun projet ne porte ce nom.')}</p>
  {:else}
    <ul class="rows">
      {#each found.slice(0, shown) as project (project.id)}
        <li class="to-link">
          <a class="whole" href="/projects/{project.id}">
            <span class="what">
              <span class="title-line">
                <bdi class="name" title={project.name}>{project.name}</bdi>
                {#if project.archived}<span class="badge warn">{t('Archivé')}</span>{/if}
                {#if project.owners === 0}<span class="badge warn">{t('Sans propriétaire')}</span>{/if}
              </span>
              <span class="meta">
                {tn(project.members, '{n} membre', '{n} membres')} · {tn(project.owners, '{n} propriétaire', '{n} propriétaires')} ·
                {tn(project.meetings, '{n} réunion', '{n} réunions')}
                {#if project.storage}· {t('{held} sur {limit}', { held: size(project.storage.bytes), limit: size(project.storage.limit) })}{/if}
              </span>
            </span>
            <Icon name="chevron" />
          </a>
          {#if project.owners === 0}
            <button type="button" class="btn sm danger" aria-label={t('Supprimer {name}', { name: project.name })} onclick={() => (deleting = project)}>{t('Supprimer')}</button>
          {/if}
        </li>
      {/each}
    </ul>
    {#if found.length > shown}
      <button type="button" class="btn more" onclick={() => (shown += 100)}>{t('Afficher la suite')}</button>
    {/if}
  {/if}
{/if}

{#if deleting}
  <DeleteProject
    name={deleting.name}
    path="/web/api/admin/projects/{deleting.id}"
    meetings={deleting.meetings}
    deleted={async () => {
      await list.load();
      deleting = null;
    }}
    refused={() => void list.load()}
    onclose={() => (deleting = null)}
  />
{/if}

<style>
  .to-link > a {
    flex: 1 1 260px;
  }
  /* Beside the row, or under it where there is no room for both. */
  .to-link > button {
    margin: 0 16px;
  }
  @media (max-width: 520px) {
    .to-link > button {
      margin-bottom: 12px;
    }
  }
  .what,
  .meta {
    display: block;
  }
</style>
