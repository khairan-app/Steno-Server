<script lang="ts">
  // Events of the audit log, fifty at a time. What to read is fixed for one list: another choice
  // makes another list.
  import { onMount, tick } from 'svelte';
  import { t } from '../from-app/i18n.svelte';
  import type { Answer } from '../lib/api';
  import { moment } from '../lib/dates';
  import type { Failure } from '../lib/failure';
  import { called, sentence, short, through, type LogEvent, type LoggedMeeting, type LogPage } from '../lib/log';
  import type { Named, Who } from '../lib/projects';
  import Problem from './Problem.svelte';

  let {
    read,
    onmeeting,
    onproject,
    onperson,
    opens,
    projects = false,
    via = false,
  }: {
    read: (before: string | null) => Promise<Answer<LogPage>>;
    /** Not given where every event is of one meeting: it is then not named. */
    onmeeting?: (id: string) => void;
    /** Which events' meetings lead anywhere: all, unless said. */
    opens?: (event: LogEvent, meeting: LoggedMeeting) => boolean;
    /** Names the project, where events are of several and there is nowhere to go from it. */
    projects?: boolean;
    /** Says what each event came through. */
    via?: boolean;
    /** Given where events are of several projects: they are then named. */
    onproject?: (project: Named) => void;
    /** Given to an administrator only. */
    onperson?: (person: Who) => void;
  } = $props();

  let events = $state.raw<LogEvent[] | null>(null);
  let next = $state<string | null>(null);
  let failure = $state<Failure | null>(null);
  let busy = $state(false);
  let list = $state<HTMLOListElement>();

  async function more(before: string | null = null) {
    busy = true;
    const answer = await read(before);
    busy = false;
    if (!answer.ok) return void (failure = answer.failure);
    failure = null;
    events = before ? [...(events ?? []), ...answer.data.events] : answer.data.events;
    next = answer.data.next;
  }

  /** The button that brought older events may be gone with the last of them: the focus follows them. */
  async function older() {
    const first = events?.length ?? 0;
    await more(next);
    await tick();
    (list?.children[first] as HTMLElement | undefined)?.focus();
  }

  /** The meetings to name: none where every event is of one, unless it links it to another. */
  const meetingsOf = ({ meeting, other_meeting }: LogEvent) => (onmeeting || other_meeting ? [meeting, other_meeting].filter((one) => one !== null) : []);

  onMount(() => void more());
</script>

{#if events === null}
  {#if !failure}<p class="quiet" role="status">{t('Chargement…')}</p>{/if}
{:else if events.length === 0}
  <p class="empty">{t('Rien à montrer pour ce choix.')}</p>
{:else}
  <ol class="rows" bind:this={list}>
    {#each events as event, i (i)}
      <li tabindex="-1">
        <div class="what">
          <bdi>{sentence(event)}</bdi>
          <div class="meta">
            <time datetime={event.at}>{moment(event.at)}</time>
            {#if event.by_administrator}<span>{t('en tant qu’administrateur')}</span>{/if}
            {#if onproject && event.project}
              {const project = $derived(event.project)}
              <button type="button" class="link" onclick={() => onproject(project)}>{t('Projet : {name}', { name: called(project) })}</button>
            {:else if projects && event.project}
              <span>{t('Projet : {name}', { name: called(event.project) })}</span>
            {/if}
            {#if via}<span>{through(event.interface)}</span>{/if}
            {#each meetingsOf(event) as meeting (meeting.id)}
              {#if onmeeting && (!opens || opens(event, meeting))}
                <button type="button" class="link" onclick={() => onmeeting(meeting.id)}>{t('Réunion {id}', { id: short(meeting.id) })}</button>
              {:else}
                <span>{t('Réunion {id}', { id: short(meeting.id) })}</span>
              {/if}
              {#if meeting.shared_by}<span>{t('partagée par {name}', { name: called(meeting.shared_by) })}</span>{/if}
            {/each}
            {#if onperson && event.by}
              {const by = $derived(event.by)}
              <button type="button" class="link" aria-label={t('Ses actions : {name}', { name: called(by) })} onclick={() => onperson(by)}>{t('Ses actions')}</button>
            {/if}
          </div>
        </div>
      </li>
    {/each}
  </ol>
  {#if next !== null}
    <button type="button" class="btn more" disabled={busy} onclick={older}>{t('Voir plus ancien')}</button>
  {/if}
{/if}
{#if failure && failure.kind !== 'signed-out'}<Problem {failure} retry={() => more(events ? next : null)} />{/if}

<style>
  .what {
    overflow-wrap: anywhere;
    font-size: var(--fs-body);
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    column-gap: 12px;
  }
</style>
