<script lang="ts">
  // What one person has a role in and why, with how old the server's knowledge of their groups is.
  import { t } from '../from-app/i18n.svelte';
  import type { PersonAccess } from '../lib/access';
  import { moment } from '../lib/dates';
  import { Remote } from '../lib/remote.svelte';
  import { roleName } from '../lib/projects';
  import Problem from './Problem.svelte';
  import ReasonList from './ReasonList.svelte';

  /** `self`: the person reading is the one it is about. */
  let { path, self = false }: { path: string; self?: boolean } = $props();

  // svelte-ignore state_referenced_locally
  const access = new Remote<PersonAccess>(path);
</script>

<div class="opened">
  {#if access.failure}<Problem failure={access.failure} retry={() => access.load()} />{/if}
  {#if access.data}
    {const data = $derived(access.data)}
    {#if data.closed}
      <p>{t('Ce compte est fermé : il n’ouvre aucun de ces projets.')}</p>
    {/if}
    {#if data.projects.length === 0}
      <p class="empty">{self ? t('Vous n’avez de rôle sur aucun projet.') : t('Cette personne n’a de rôle sur aucun projet.')}</p>
    {:else}
      <ul class="projects">
        {#each data.projects as project (project.id)}
          <li>
            {#if self}
              <a href="/projects/{project.id}"><bdi>{project.name}</bdi></a>
            {:else}
              <strong><bdi>{project.name}</bdi></strong>
            {/if}
            <span class="quiet">{roleName(project.role)}{project.archived ? ` · ${t('Archivé')}` : ''}</span>
            <ReasonList reasons={project.reasons} {self} />
          </li>
        {/each}
      </ul>
      {#if data.more}<p class="quiet">{t('Seuls les {n} premiers projets, par nom, sont affichés.', { n: data.projects.length })}</p>{/if}
    {/if}
    {#if data.groups_chosen}
      <p class="quiet">
        {#if data.groups_at}
          {self
            ? t('L’annuaire a dit vos groupes pour la dernière fois le {date}. Rien de plus récent n’est connu.', { date: moment(data.groups_at) })
            : t('L’annuaire a dit les groupes de cette personne pour la dernière fois le {date}. Rien de plus récent n’est connu.', { date: moment(data.groups_at) })}
        {:else}
          {self ? t('L’annuaire n’a encore rien dit de vos groupes.') : t('L’annuaire n’a encore rien dit des groupes de cette personne.')}
        {/if}
      </p>
    {/if}
  {:else if !access.failure}
    <p class="quiet" role="status">{t('Chargement…')}</p>
  {/if}
</div>

<style>
  .projects {
    margin: 8px 0;
    padding: 0;
    list-style: none;
  }
  .projects li {
    margin-bottom: 8px;
    overflow-wrap: anywhere;
  }
</style>
