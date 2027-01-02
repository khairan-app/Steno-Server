<script lang="ts">
  // The meetings that are, or may be, the same as one the person shared (#47), and what they say of it. Any of
  // those who shared them says it for everybody.
  import { onMount, tick } from 'svelte';
  import { t } from '../from-app/i18n.svelte';
  import { change, get } from '../lib/api';
  import { moment } from '../lib/dates';
  import type { Failure } from '../lib/failure';
  import { called, short } from '../lib/log';
  import { announce } from '../lib/notice.svelte';
  import type { Who } from '../lib/projects';
  import Problem from './Problem.svelte';

  let { meeting, onsaid }: { meeting: string; /** Something was written in the log. */ onsaid: () => void } = $props();

  interface Recorded {
    id: string;
    link: 'same_file' | 'linked' | 'suggested' | 'undone';
    shared_by: Who;
    started_at: string | null;
    ended_at: string | null;
  }

  let meetings = $state.raw<Recorded[]>([]);
  let archived = $state(false);
  let failure = $state<Failure | null>(null);
  let refused = $state<Failure | null>(null);
  let busy = false;
  let heading = $state<HTMLHeadingElement>();
  let list = $state<HTMLUListElement>();
  let reason = $state<HTMLDivElement>();

  async function load() {
    const answer = await get<{ archived: boolean; meetings: Recorded[] }>(`/web/api/me/meetings/${meeting}/same`);
    failure = answer.ok ? null : answer.failure;
    if (answer.ok) ({ archived, meetings } = answer.data);
  }

  const standing = (one: Recorded) =>
    ({
      same_file: t('Le même fichier : ce lien ne peut pas être défait.'),
      linked: t('Liée : c’est la même réunion.'),
      suggested: t('Pas liée : est-ce la même réunion ?'),
      undone: t('Pas liée : quelqu’un a dit que ce n’est pas la même réunion.'),
    })[one.link];

  async function say(one: Recorded, same: boolean) {
    if (busy) return;
    busy = true;
    const path = `/web/api/me/meetings/${meeting}/same/${one.id}`;
    const answer = same ? await change('PUT', path, {}) : await change('DELETE', path);
    refused = answer.ok ? null : answer.failure;
    // What was refused is not as the page says either: withdrawn, moved or archived meanwhile.
    await load();
    busy = false;
    if (answer.ok) {
      announce(same ? t('C’est noté : c’est la même réunion.') : t('C’est noté : ce n’est pas la même réunion.'));
      onsaid();
    }
    await tick();
    // The button that was pressed is there still, when what was refused changed nothing.
    if (!answer.ok && document.activeElement !== document.body) return;
    // It is gone: its line has the focus, or what is left when the line went with it.
    const at = meetings.findIndex((m) => m.id === one.id);
    (at < 0 ? (heading ?? reason) : list?.querySelectorAll('li')[at])?.focus();
  }

  onMount(() => void load());
</script>

{#if meetings.length > 0}
  <h3 tabindex="-1" bind:this={heading}>{t('La même réunion ?')}</h3>
  <p>{t('Ces réunions du même projet ont eu lieu en même temps que celle-ci, viennent du même fichier, ou quelqu’un a déjà dit si c’est la même. Un lien dit à l’application que c’est la même réunion. Il ne change aucune des deux et ne les fusionne pas. Chaque personne qui a partagé l’une des deux peut en décider, pour tout le monde.')}</p>
  {#if archived}<p class="meta">{t('Ce projet est archivé : un lien peut encore être défait, mais pas ajouté.')}</p>{/if}
  <ul class="rows" bind:this={list}>
    {#each meetings as one (one.id)}
      <li tabindex="-1">
        <div class="what">
          <strong>{t('Réunion {id}', { id: short(one.id) })}</strong>
          <div>{standing(one)}</div>
          <div class="meta">
            {t('partagée par {name}', { name: called(one.shared_by) })}
            {#if one.started_at} · {t('Commencée le {date}', { date: moment(one.started_at) })}{/if}
            {#if one.ended_at} · {t('Terminée le {date}', { date: moment(one.ended_at) })}{/if}
          </div>
        </div>
        <div class="does">
          {#if (one.link === 'suggested' || one.link === 'undone') && !archived}
            <button type="button" class="btn sm" aria-label={t('C’est la même réunion : réunion {id}', { id: short(one.id) })} onclick={() => say(one, true)}>{t('C’est la même réunion')}</button>
          {/if}
          {#if one.link === 'suggested' || one.link === 'linked'}
            <button type="button" class="btn sm" aria-label={t('Ce n’est pas la même : réunion {id}', { id: short(one.id) })} onclick={() => say(one, false)}>{t('Ce n’est pas la même')}</button>
          {/if}
        </div>
      </li>
    {/each}
  </ul>
{/if}
{#if refused && refused.kind !== 'signed-out'}<div tabindex="-1" bind:this={reason}><Problem failure={refused} /></div>{/if}
{#if failure && failure.kind !== 'signed-out'}<Problem {failure} retry={load} />{/if}

<style>
  h3 {
    margin: 16px 0 4px;
    font-size: var(--fs-body);
  }
  strong {
    font-size: var(--fs-body);
  }
  p.meta {
    margin-top: 8px;
  }
</style>
