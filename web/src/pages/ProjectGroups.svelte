<script lang="ts">
  import Dialog from '../components/Dialog.svelte';
  import RoleChoice from '../components/RoleChoice.svelte';
  import { t, tn } from '../from-app/i18n.svelte';
  import { change, get } from '../lib/api';
  import type { Failure } from '../lib/failure';
  import { announce } from '../lib/notice.svelte';
  import { roleName, ROLES, type GroupRole, type Named, type Project, type Role } from '../lib/projects';
  import { navigate } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';

  let { base, project, changed }: { base: string; project: Project; changed: () => Promise<void> } = $props();

  /** Names shown for a group, before « and N others ». */
  const SHOWN = 10;

  // Those an administrator chose: only asked for by who may give one a role.
  let chosen = $state.raw<Named[]>([]);
  $effect(() => {
    if (project.may_manage) void get<{ groups: Named[] }>(`${base}/groups`).then((answer) => answer.ok && (chosen = answer.data.groups));
  });
  const free = $derived(chosen.filter((group) => !project.groups.some((g) => g.id === group.id)));

  let picked = $state('');
  let asked = $state<{ what: 'add' | 'role' | 'remove'; group: Named } | null>(null);
  let role = $state<Role>('reader');
  let failure = $state<Failure | null>(null);

  function ask(what: 'add' | 'role' | 'remove', group: Named, current: Role = 'reader') {
    [asked, role, failure] = [{ what, group }, current, null];
  }

  function add(event: SubmitEvent) {
    event.preventDefault();
    const group = free.find((g) => g.id === picked);
    if (group) ask('add', group);
  }

  /**
   * What the question would leave of one's own role: `null` for none, `undefined` when it takes
   * nothing from it.
   */
  const lowered = $derived.by((): Role | null | undefined => {
    const me = project.members.find((m) => m.id === session.me?.id);
    if (!asked || !me?.through.includes(asked.group.id)) return undefined;
    const group = asked.group.id;
    const others = project.groups.filter((g) => g.id !== group && me.through.includes(g.id)).map((g) => g.role);
    const left = [me.own_role, ...others, asked.what === 'remove' ? null : role];
    const after = [...ROLES].reverse().find((each) => left.includes(each)) ?? null;
    return after === null || ROLES.indexOf(after) < ROLES.indexOf(me.role) ? after : undefined;
  });

  /** `withoutOwner`: an administrator saying that the project may be left without one. */
  async function carryOut(withoutOwner = false) {
    if (!asked) return;
    const path = `${base}/groups/${asked.group.id}${withoutOwner ? '?leave_without_owner=true' : ''}`;
    const answer = asked.what === 'remove' ? await change('DELETE', path) : await change('PUT', path, { role });
    if (!answer.ok) return void (failure = answer.failure);
    const gone = lowered === null;
    announce(asked.what === 'remove' ? t('Le groupe n’a plus de rôle dans ce projet.') : t('Le rôle du groupe a été enregistré.'));
    // Nothing of this page is theirs any more.
    if (gone) return navigate('/');
    picked = '';
    await changed();
    asked = null;
  }

  function known(group: GroupRole): string {
    const names = project.members.filter((m) => m.through.includes(group.id)).map((m) => m.name);
    if (!names.length) return t('Aucune personne connue de ce serveur pour le moment.');
    const listed = names.slice(0, SHOWN).join(', ');
    const more = names.length - SHOWN;
    return more > 0 ? `${listed} ${tn(more, 'et {n} autre', 'et {n} autres')}` : listed;
  }
</script>

{#if project.may_manage || project.groups.length}
  <section class="section" aria-labelledby="groups">
    <h2 id="groups">{t('Groupes')}</h2>
    <p>{t('Un groupe de l’annuaire donne son rôle à ses membres, une fois qu’ils se sont connectés à ce serveur.')}</p>
    {#if project.groups.length}
      <ul class="rows">
        {#each project.groups as group (group.id)}
          <li>
            <div class="what">
              <bdi class="name" title={group.name}>{group.name}</bdi>
              <div class="meta"><bdi>{known(group)}</bdi></div>
            </div>
            <span class="role">{roleName(group.role)}</span>
            {#if project.may_manage}
              <div class="does">
                <button type="button" class="btn sm" aria-label={t('Modifier le rôle du groupe {group}', { group: group.name })} onclick={() => ask('role', group, group.role)}>{t('Modifier le rôle')}</button>
                <button type="button" class="btn sm danger" aria-label={t('Retirer le rôle du groupe {group}', { group: group.name })} onclick={() => ask('remove', group)}>{t('Retirer')}</button>
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#if project.may_manage}
      {#if free.length}
        <form class="form" onsubmit={add}>
          <select class="input" aria-label={t('Groupe à ajouter')} bind:value={picked} required>
            <option value="" disabled>{t('Choisir un groupe')}</option>
            {#each free as group (group.id)}<option value={group.id}>{group.name}</option>{/each}
          </select>
          <button type="submit" class="btn">{t('Ajouter')}</button>
        </form>
      {:else if !chosen.length}
        <p class="quiet">{t('Aucun groupe n’a été choisi par un administrateur.')}</p>
      {/if}
    {/if}
  </section>
{/if}

{#snippet mine()}
  {#if lowered === null}
    <p><strong>{t('Vous tenez votre rôle de ce groupe : vous ne serez plus membre de ce projet.')}</strong></p>
  {:else if lowered}
    <p><strong>{t('Vous tenez votre rôle de ce groupe : il deviendra « {role} ».', { role: roleName(lowered) })}</strong></p>
  {/if}
{/snippet}

{#if asked?.what === 'remove'}
  <Dialog title={t('Retirer le rôle du groupe {group} ?', { group: asked.group.name })} confirm={t('Retirer le rôle')} danger {failure} onconfirm={() => carryOut()} onclose={() => (asked = null)}>
    <p>{t('Les personnes qui ne tiennent leur rôle que de ce groupe ne verront plus ce projet, et leur application supprimera les copies de ses réunions.')}</p>
    <p>{t('Ce qui a déjà été exporté ou copié n’est pas repris.')}</p>
    {@render mine()}
    {#snippet instead()}
      {#if failure?.kind === 'last-owner' && session.me?.role === 'admin'}
        <button type="button" class="btn danger" onclick={() => carryOut(true)}>{t('Retirer quand même')}</button>
      {/if}
    {/snippet}
  </Dialog>
{:else if asked}
  <Dialog title={t('Rôle du groupe {group}', { group: asked.group.name })} confirm={asked.what === 'add' ? t('Ajouter au projet') : t('Enregistrer')} {failure} onconfirm={() => carryOut()} onclose={() => (asked = null)}>
    <RoleChoice bind:role />
    {@render mine()}
    {#snippet instead()}
      {#if failure?.kind === 'last-owner' && session.me?.role === 'admin'}
        <button type="button" class="btn danger" onclick={() => carryOut(true)}>{t('Laisser le projet sans propriétaire')}</button>
      {/if}
    {/snippet}
  </Dialog>
{/if}

<style>
  .role {
    min-width: 92px;
    font-weight: 500;
  }
  .what {
    overflow-wrap: anywhere;
  }
  /* In one column with the members' roles and buttons. */
  .does {
    justify-content: flex-end;
    min-width: 236px;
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
