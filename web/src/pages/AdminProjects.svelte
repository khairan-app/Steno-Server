<script lang="ts">
  import AdminHead from '../components/AdminHead.svelte';
  import Problem from '../components/Problem.svelte';
  import Icon from '../from-app/Icon.svelte';
  import { t, tn } from '../from-app/i18n.svelte';
  import { matches } from '../lib/filter';
  import { Remote } from '../lib/remote.svelte';
  import { session } from '../lib/session.svelte';

  interface Counted {
    id: string;
    name: string;
    members: number;
    owners: number;
    meetings: number;
    archived: boolean;
  }

  const list = new Remote<{ projects: Counted[] }>('/web/api/admin/projects');
  let typed = $state('');
  let shown = $state(100);
  const found = $derived((list.data?.projects ?? []).filter((p) => matches(typed, p.name)));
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

<style>
  .what,
  .meta {
    display: block;
  }
</style>
