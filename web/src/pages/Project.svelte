<script lang="ts">
  import MemberReasons from '../components/MemberReasons.svelte';
  import { untrack } from 'svelte';
  import DeleteProject from '../components/DeleteProject.svelte';
  import Dialog from '../components/Dialog.svelte';
  import EndChoice from '../components/EndChoice.svelte';
  import Problem from '../components/Problem.svelte';
  import RoleChoice from '../components/RoleChoice.svelte';
  import { t, tn } from '../from-app/i18n.svelte';
  import { change } from '../lib/api';
  import { day, until } from '../lib/dates';
  import { endOf, endsAsked, endsSoon, type End } from '../lib/ends';
  import { explain, type Failure } from '../lib/failure';
  import { matches } from '../lib/filter';
  import { announce } from '../lib/notice.svelte';
  import { nameOf, roleCan, roleName, ROLES, type Member, type Project, type Role } from '../lib/projects';
  import { Remote } from '../lib/remote.svelte';
  import { arrival, navigate, router } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';
  import { size } from '../lib/size';
  import AddPerson from './AddPerson.svelte';
  import ProjectGroups from './ProjectGroups.svelte';
  import ProjectHistory from './ProjectHistory.svelte';
  import ProjectReadings from './ProjectReadings.svelte';

  // A page is made for one project: another one gets a new page.
  let { id }: { id: string } = $props();
  const base = untrack(() => `/web/api/projects/${id}`);
  const project = new Remote<Project>(base);
  const myId = $derived(session.me?.id);
  const isAdmin = $derived(session.me?.role === 'admin');

  /** Counts the changes made here, so that the history is read again. */
  let changes = $state(0);

  async function reload() {
    changes += 1;
    await project.load();
  }

  // Seen by who is no member, a project is a matter of the administration.
  $effect(() => {
    router.administering = project.data !== null && project.data.role === null;
  });

  // Archiving, reopening, deleting: an owner's.
  let lifecycle = $state<'archive' | 'reopen' | 'delete' | null>(null);
  let lifecycleFailure = $state<Failure | null>(null);

  function askLifecycle(next: 'archive' | 'reopen' | 'delete') {
    [lifecycle, lifecycleFailure] = [next, null];
  }

  async function archiveOrReopen(how: 'archive' | 'reopen') {
    const answer = await change('POST', `${base}/${how}`, {});
    if (!answer.ok) return void (lifecycleFailure = answer.failure);
    announce(how === 'archive' ? t('Le projet a été archivé.') : t('Le projet a été rouvert.'));
    await reload();
    lifecycle = null;
  }

  // A group brings members by the thousand: the first ones, and a filter for the others.
  const PAGE = 100;
  let typed = $state('');
  let shown = $state(PAGE);
  /** The members whose reasons are open. */
  let opened = $state<Record<string, boolean>>({});
  const many = $derived((project.data?.members.length ?? 0) > PAGE);
  // Those whose role ends soon come first: they are the ones to decide about.
  const sorted = $derived([...(project.data?.members ?? [])].sort((a, b) => Number(endsSoon(b.ends_at)) - Number(endsSoon(a.ends_at))));
  const found = $derived(sorted.filter((m) => !many || matches(typed, m.name)));
  /** My own end, when it ends my membership: no group keeps me here. */
  const myEnd = $derived(project.data?.members.find((m) => m.id === myId && !m.through.length)?.ends_at ?? null);

  // Renaming, in place.
  let renaming = $state(false);
  let name = $state('');
  let renameFailure = $state<Failure | null>(null);
  let renameButton = $state<HTMLButtonElement>();

  function rename() {
    [renaming, name, renameFailure] = [true, project.data?.name ?? '', null];
  }

  function stopRenaming() {
    renaming = false;
    queueMicrotask(() => renameButton?.focus());
  }

  async function saveName(event: SubmitEvent) {
    event.preventDefault();
    const answer = await change('PATCH', base, { name: name.trim() });
    if (!answer.ok) return void (renameFailure = answer.failure);
    await reload();
    announce(t('Le projet a été renommé.'));
    stopRenaming();
  }

  const focus = (input: HTMLInputElement) => input.select();

  // Members: each change asks first.
  type Asked =
    | { what: 'role'; member: Member }
    | { what: 'remove'; member: Member }
    | { what: 'leave' }
    | { what: 'join' };
  let asked = $state<Asked | null>(null);
  let role = $state<Role>('reader');
  let end = $state<End>(endOf(null));
  let failure = $state<Failure | null>(null);

  function ask(next: Asked) {
    failure = null;
    role = next.what === 'role' ? (next.member.own_role ?? next.member.role) : 'reader';
    end = endOf(next.what === 'role' ? next.member.ends_at : null);
    asked = next;
  }

  /** `withoutOwner`: an administrator saying that the project may be left without one. */
  async function carryOut(withoutOwner = false) {
    if (!asked || !myId) return;
    const person = asked.what === 'leave' || asked.what === 'join' ? myId : asked.member.id;
    const path = `${base}/members/${person}${withoutOwner ? '?leave_without_owner=true' : ''}`;
    const answer =
      asked.what === 'remove' || asked.what === 'leave' ? await change('DELETE', path) : await change('PUT', path, { role, ...endsAsked(end, role) });
    if (!answer.ok) {
      // A group gives the role: read again, to say which.
      if (answer.failure.kind === 'through-group') await reload();
      return void (failure = answer.failure);
    }
    if (stays && (asked.what === 'remove' || asked.what === 'leave')) {
      announce(t('Le rôle donné à son nom a été retiré.'));
      await reload();
      return void (asked = null);
    }
    const done = {
      role: t('Le rôle a été modifié.'),
      remove: t('La personne a été retirée du projet.'),
      leave: t('Vous avez quitté le projet.'),
      join: t('Vous avez rejoint le projet.'),
    }[asked.what];
    announce(done);
    if (asked.what === 'leave') return navigate('/');
    // Read again before the question closes: the focus goes back to a button only if it stays.
    await reload();
    asked = null;
  }

  const groupNames = (member: Member) =>
    member.through.map((group) => project.data?.groups.find((g) => g.id === group)?.name).join(', ');

  /** Where the role comes from: given by name, by groups of the directory, or both. */
  function source(member: Member): string {
    const ends = member.ends_at ? t('Jusqu’au {date}', { date: until(member.ends_at) }) : '';
    if (!member.through.length) return [granted(member), ends].filter(Boolean).join(' · ');
    const through = theGroups(member);
    if (member.own_role) {
      const vars = { own: roleName(member.own_role), through, role: roleName(groupRole(member)) };
      return [granted(member), t('À son nom : {own}. Par {through} : {role}. Le plus élevé s’applique.', vars), ends].filter(Boolean).join(' · ');
    }
    return member.by_administrator ? t('Par {through} · avec l’intervention d’un administrateur', { through }) : t('Par {through}', { through });
  }

  const theGroups = (member: Member) =>
    member.through.length > 1 ? t('les groupes {group}', { group: groupNames(member) }) : t('le groupe {group}', { group: groupNames(member) });

  /** The highest role that a person's groups give them here. */
  const groupRole = (member: Member): Role =>
    [...ROLES].reverse().find((each) => project.data?.groups.some((g) => g.role === each && member.through.includes(g.id))) ?? member.role;

  /** The member a question is about, as the page last read them. */
  const askedMember = $derived.by(() => {
    if (!asked || asked.what === 'join') return undefined;
    const id = asked.what === 'leave' ? myId : asked.member.id;
    return project.data?.members.find((m) => m.id === id);
  });
  /** Removing the role by name leaves them in the project, by a group. */
  const stays = $derived(asked !== null && asked.what !== 'role' && !!askedMember?.through.length);

  function granted(member: Member): string {
    if (!member.granted_by || !member.granted_at) return '';
    const vars = { by: nameOf(member.granted_by), date: day(member.granted_at) };
    if (member.granted_by.id === member.id) {
      return member.by_administrator ? t('A rejoint comme administrateur le {date}', vars) : t('Membre depuis le {date}', vars);
    }
    return member.by_administrator
      ? t('Rôle donné par {by} le {date} · avec l’intervention d’un administrateur', vars)
      : t('Rôle donné par {by} le {date}', vars);
  }
</script>

<svelte:head><title>{project.data?.name ?? t('Projet')} · {session.server || 'Khairan'}</title></svelte:head>

{#if project.data === null}
  {#if project.failure}
    <Problem page failure={project.failure} retry={() => project.load()} />
  {:else}
    <p class="quiet" role="status">{t('Chargement…')}</p>
  {/if}
{:else}
  {const data = $derived(project.data)}
  {#if data.role}
    <a class="back" href="/">← {t('Mes projets')}</a>
  {:else}
    <a class="back" href="/admin/projects">← {t('Tous les projets')}</a>
  {/if}

  {#if renaming}
    <form class="form" onsubmit={saveName}>
      <input class="input" aria-label={t('Nom du projet')} bind:value={name} maxlength="120" required autocomplete="off" {@attach focus} onkeydown={(e) => e.key === 'Escape' && stopRenaming()} />
      <button type="submit" class="btn primary">{t('Enregistrer')}</button>
      <button type="button" class="btn" onclick={stopRenaming}>{t('Annuler')}</button>
    </form>
    <h1 class="sr-only"><bdi>{data.name}</bdi></h1>
    {#if renameFailure && renameFailure.kind !== 'signed-out'}<p class="problem" role="alert">{explain(renameFailure)}</p>{/if}
  {:else}
    <div class="page-head">
      <h1 class="name" tabindex="-1" {@attach arrival} title={data.name}><bdi>{data.name}</bdi></h1>
      {#if data.may_manage}
        <button type="button" class="btn" bind:this={renameButton} onclick={rename}>{t('Renommer')}</button>
      {/if}
    </div>
  {/if}

  <p class="lead">
    {#if data.role}{t('Votre rôle : {role}', { role: roleName(data.role) })}. {/if}
    {#if myEnd}{t('Jusqu’au {date}.', { date: until(myEnd) })} {/if}
    {t('Les réunions se partagent depuis l’application Khairan.')}
  </p>
  {#if data.storage}
    <p class="held">{t('Ses réunions partagées occupent {held} sur {limit}.', { held: size(data.storage.bytes), limit: size(data.storage.limit) })}</p>
  {/if}

  {#if project.failure}<Problem failure={project.failure} retry={() => project.load()} />{/if}

  {#if data.archived}
    <p class="note warn">
      <span class="badge warn">{t('Archivé')}</span>
      <span>{t('Ce projet est archivé : ses réunions se lisent et se synchronisent comme avant, mais rien de nouveau n’y entre.')}</span>
    </p>
  {/if}

  {#if !data.role}
    <div class="note">
      <p>{t('Vous n’êtes pas membre de ce projet. Vous le gérez comme administrateur, sans accès à ses réunions.')}</p>
      <button type="button" class="btn" onclick={() => ask({ what: 'join' })}>{t('Rejoindre le projet')}</button>
    </div>
  {/if}

  <section class="section" aria-labelledby="members">
    <h2 id="members">{t('Membres')} <span class="quiet">({data.members.length})</span></h2>
    {#if many}
      <div class="filter">
        <input class="input" type="search" aria-label={t('Filtrer les membres')} placeholder={t('Filtrer les membres')} bind:value={typed} oninput={() => (shown = PAGE)} />
        <span class="quiet" role="status">{tn(found.length, '{n} personne', '{n} personnes')}</span>
      </div>
    {/if}
    {#if data.members.length === 0}
      <p class="empty">{t('Ce projet n’a plus aucun membre.')}</p>
    {:else if found.length === 0}
      <p class="empty">{t('Personne ne correspond.')}</p>
    {:else}
      <ul class="rows">
        {#each found.slice(0, shown) as member (member.id)}
          <li>
            <div class="what">
              <span class="title-line">
                <bdi class="name" title={member.name}>{member.name}</bdi>
                {#if member.id === myId}<span class="badge">{t('Vous')}</span>{/if}
                {#if member.closed}<span class="badge warn">{t('Compte fermé')}</span>{/if}
                {#if endsSoon(member.ends_at)}<span class="badge warn">{t('Se termine bientôt')}</span>{/if}
              </span>
              <div class="meta"><bdi>{source(member)}</bdi></div>
            </div>
            <span class="role">{roleName(member.role)}</span>
            {#if data.may_manage || member.id === myId}
              <div class="does">
                {#if data.may_manage}
                  <!-- A role given by name alone is said whole on the line above. -->
                  {#if member.through.length}
                    <button type="button" class="btn sm" aria-label={t('Pourquoi {name} a accès', { name: member.name })} aria-expanded={!!opened[member.id]} onclick={() => (opened[member.id] = !opened[member.id])}>{t('Pourquoi ?')}</button>
                  {/if}
                  <button type="button" class="btn sm" aria-label={t('Modifier le rôle de {name}', { name: member.name })} onclick={() => ask({ what: 'role', member })}>{t('Modifier le rôle')}</button>
                {/if}
                <!-- What only a group gives ends with the group's role, not by name. -->
                {#if member.own_role && member.id === myId}
                  <button type="button" class="btn sm danger" onclick={() => ask({ what: 'leave' })}>{t('Quitter le projet')}</button>
                {:else if member.own_role}
                  <button type="button" class="btn sm danger" aria-label={t('Retirer {name}', { name: member.name })} onclick={() => ask({ what: 'remove', member })}>{t('Retirer')}</button>
                {/if}
              </div>
            {/if}
            <!-- Read again when the line changes: what was open would say the old reasons. -->
            {#if data.may_manage && member.through.length && opened[member.id]}
              {#key member}<MemberReasons path="{base}/members/{member.id}/why" self={member.id === myId} />{/key}
            {/if}
          </li>
        {/each}
      </ul>
      {#if found.length > shown}
        <button type="button" class="btn more" onclick={() => (shown += PAGE)}>{t('Afficher la suite')}</button>
      {/if}
    {/if}
    <details>
      <summary>{t('Ce que permet chaque rôle')}</summary>
      <dl>
        {#each ROLES as each (each)}
          <dt>{roleName(each)}</dt>
          <dd>{roleCan(each)}</dd>
        {/each}
      </dl>
    </details>
  </section>

  <ProjectGroups {base} project={data} changed={reload} />

  {#if data.may_manage}
    <AddPerson {base} project={data} added={reload} />
    <ProjectHistory {base} {changes} />
    <ProjectReadings {base} />
  {/if}

  {#if data.role === 'owner'}
    <section class="section" aria-labelledby="end">
      <h2 id="end">{t('Archiver ou supprimer')}</h2>
      <p>
        {data.archived
          ? t('Rouvert, le projet reçoit de nouveau des réunions. Supprimé, il disparaît du serveur.')
          : t('Archivé, le projet se lit comme avant mais ne reçoit plus rien. Supprimé, il disparaît du serveur.')}
      </p>
      <div class="end">
        {#if data.archived}
          <button type="button" class="btn" onclick={() => askLifecycle('reopen')}>{t('Rouvrir le projet')}</button>
        {:else}
          <button type="button" class="btn" onclick={() => askLifecycle('archive')}>{t('Archiver le projet')}</button>
        {/if}
        <button type="button" class="btn danger" onclick={() => askLifecycle('delete')}>{t('Supprimer le projet')}</button>
      </div>
    </section>
  {/if}

  {#if lifecycle === 'delete'}
    <DeleteProject name={data.name} path={base} deleted={() => navigate('/')} onclose={() => (lifecycle = null)} />
  {:else if lifecycle}
    {const archiving = $derived(lifecycle === 'archive')}
    <Dialog
      title={archiving ? t('Archiver « {project} » ?', { project: data.name }) : t('Rouvrir « {project} » ?', { project: data.name })}
      confirm={archiving ? t('Archiver') : t('Rouvrir')}
      failure={lifecycleFailure}
      onconfirm={() => archiveOrReopen(archiving ? 'archive' : 'reopen')}
      onclose={() => (lifecycle = null)}
    >
      {#if archiving}
        <p>{t('Ses réunions se lisent et se synchronisent comme avant, mais rien de nouveau n’y entre. Un propriétaire peut le rouvrir à tout moment.')}</p>
      {:else}
        <p>{t('Les propriétaires et les contributeurs pourront de nouveau y partager des réunions.')}</p>
      {/if}
    </Dialog>
  {/if}

  {#if asked?.what === 'role'}
    <Dialog title={t('Rôle de {name}', { name: asked.member.name })} confirm={t('Enregistrer')} {failure} onconfirm={() => carryOut()} onclose={() => (asked = null)}>
      <RoleChoice bind:role />
      <EndChoice bind:end {role} />
      {#if asked.member.through.length}
        <p>{t('Un groupe lui donne aussi un rôle : le plus élevé des deux s’applique.')}</p>
      {/if}
      {#snippet instead()}
        {#if failure?.kind === 'last-owner' && isAdmin}
          <button type="button" class="btn danger" onclick={() => carryOut(true)}>{t('Laisser le projet sans propriétaire')}</button>
        {/if}
      {/snippet}
    </Dialog>
  {:else if asked?.what === 'join'}
    <Dialog title={t('Rejoindre le projet')} confirm={t('Rejoindre')} {failure} onconfirm={() => carryOut()} onclose={() => (asked = null)}>
      <p>{t('Vous aurez accès à ses réunions, selon le rôle choisi. Les propriétaires du projet verront que vous l’avez rejoint, et quand.')}</p>
      <RoleChoice bind:role />
      <EndChoice bind:end {role} />
    </Dialog>
  {:else if asked}
    {const leaving = $derived(asked.what === 'leave')}
    <Dialog
      title={leaving ? t('Quitter « {project} » ?', { project: data.name }) : t('Retirer {name} du projet ?', { name: asked.what === 'remove' ? asked.member.name : '' })}
      confirm={leaving ? t('Quitter le projet') : t('Retirer du projet')}
      danger
      {failure}
      onconfirm={() => carryOut()}
      onclose={() => (asked = null)}
    >
      {#if stays && askedMember}
        {const vars = $derived({ through: theGroups(askedMember), role: roleName(groupRole(askedMember)) })}
        <p>{leaving ? t('Vous restez membre par {through}, avec le rôle {role}.', vars) : t('Cette personne reste membre par {through}, avec le rôle {role}.', vars)}</p>
        <p>{t('Ce rôle se change dans « Groupes », plus bas, ou en sortant la personne du groupe dans l’annuaire.')}</p>
      {:else if leaving}
        <p>{t('Vous ne verrez plus ce projet. Votre application Khairan supprimera les copies de ses réunions à la prochaine synchronisation.')}</p>
      {:else}
        <p>{t('Cette personne ne verra plus ce projet. Son application Khairan supprimera les copies de ses réunions à la prochaine synchronisation.')}</p>
      {/if}
      {#if !stays}<p>{t('Ce qui a déjà été exporté ou copié n’est pas repris.')}</p>{/if}
      {#snippet instead()}
        {#if failure?.kind === 'through-group' && askedMember?.through.length}
          <p>{t('Il vient par {through}.', { through: theGroups(askedMember) })}</p>
        {:else if failure?.kind === 'last-owner' && isAdmin}
          <button type="button" class="btn danger" onclick={() => carryOut(true)}>{leaving ? t('Quitter quand même') : t('Retirer quand même')}</button>
        {/if}
      {/snippet}
    </Dialog>
  {/if}
{/if}

<style>
  .back {
    display: inline-block;
    margin-bottom: 8px;
    color: var(--accent-text);
    text-decoration: none;
  }
  .page-head h1 {
    font-size: var(--fs-h1);
  }
  .role {
    min-width: 92px;
    font-weight: 500;
  }
  /* The same width for every member, so that the roles stand in one column. */
  .does {
    justify-content: flex-end;
    min-width: 236px;
  }
  details {
    margin-top: 10px;
    color: var(--text-2);
  }
  summary {
    padding: 4px 0;
  }
  dl {
    margin: 4px 0 0;
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 4px 12px;
  }
  dt {
    font-weight: 600;
    color: var(--text);
  }
  dd {
    margin: 0;
  }
  .form {
    margin-bottom: 8px;
  }
  .end {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  @media (max-width: 520px) {
    .role {
      min-width: 100%;
    }
    .does {
      justify-content: flex-start;
      min-width: 100%;
    }
  }
</style>
