<script lang="ts">
  // « Ma trace »: what the log says of the person who asks, and who received what they shared. Each
  // part is read when it is opened.
  import { onMount, tick } from 'svelte';
  import { t } from '../from-app/i18n.svelte';
  import { get } from '../lib/api';
  import { moment } from '../lib/dates';
  import type { Failure } from '../lib/failure';
  import { called, refusedDownload, short, type LogEvent, type LogPage } from '../lib/log';
  import type { Named } from '../lib/projects';
  import { recheck, session } from '../lib/session.svelte';
  import LogList from './LogList.svelte';
  import Problem from './Problem.svelte';

  interface Meeting {
    id: string;
    project: Named;
    started_at: string | null;
    ended_at: string | null;
    sent_at: string;
  }

  /** Whether the log was asked for. */
  let mine = $state(false);
  let logHeading = $state<HTMLHeadingElement>();

  /** The button goes: the focus stays in the section. */
  function showLog() {
    mine = true;
    logHeading?.focus();
  }

  /** The meetings read so far, `null` until asked for. */
  let meetings = $state.raw<Meeting[] | null>(null);
  let next = $state<string | null>(null);
  let failure = $state<Failure | null>(null);
  let busy = $state(false);
  /** The meeting opened, whether the list was asked for or not. */
  let open = $state<string | null>(null);
  let heading = $state<HTMLHeadingElement>();
  let list = $state<HTMLDivElement>();

  /** The server sends them project by project. */
  const projects = $derived.by(() => {
    const found: { project: Named; meetings: Meeting[] }[] = [];
    for (const meeting of meetings ?? []) {
      if (found.at(-1)?.project.id !== meeting.project.id) found.push({ project: meeting.project, meetings: [] });
      found.at(-1)!.meetings.push(meeting);
    }
    return found;
  });

  async function load(before: string | null = null) {
    busy = true;
    const answer = await get<{ meetings: Meeting[]; next: string | null }>(`/web/api/me/meetings${before ? `?before=${encodeURIComponent(before)}` : ''}`);
    busy = false;
    if (!answer.ok) return void (failure = answer.failure);
    failure = null;
    meetings = before ? [...(meetings ?? []), ...answer.data.meetings] : answer.data.meetings;
    next = answer.data.next;
  }

  async function more() {
    const first = meetings?.length ?? 0;
    await load(next);
    await tick();
    list?.querySelectorAll('li')[first]?.focus();
  }

  async function show(meeting: string | null) {
    open = meeting;
    if (meeting === null && meetings === null) await load();
    await tick();
    heading?.focus();
  }

  /** A meeting of an event that the person shared: only those open. */
  const shared = (event: LogEvent) =>
    event.meeting?.shared_by?.id === session.me?.id || (event.action === 'meeting_withdrawn' && event.by?.id === session.me?.id);

  const page = (base: string) => (before: string | null) => get<LogPage>(`${base}${before ? `?before=${before}` : ''}`);

  let sentBack = $state(location.search);
  const refusal = $derived(refusedDownload(sentBack, true));

  /** A form, so that the browser writes the file as it comes. */
  async function download(event: SubmitEvent) {
    event.preventDefault();
    const form = event.currentTarget as HTMLFormElement;
    sentBack = '';
    if (!(await recheck())) return void (session.ended = true);
    form.submit();
  }

  onMount(() => {
    // Said once: a reload or a shared address says nothing of it.
    if (location.search) history.replaceState(history.state, '', location.pathname);
  });
</script>

<section class="section" aria-labelledby="mine">
  <h2 id="mine" tabindex="-1" bind:this={logHeading}>{t('Ce que le journal dit de vous')}</h2>
  <p>{t('Ce que vous avez fait sur ce serveur et ce que le journal dit à votre sujet, du plus récent au plus ancien. Un projet ou un groupe que vous ne voyez plus est désigné par le début de son identifiant.')}</p>
  {#if refusal}<div class="note warn" role="alert"><p>{refusal}</p></div>{/if}
  <div class="does">
    {#if !mine}<button type="button" class="btn" onclick={showLog}>{t('Afficher mon journal')}</button>{/if}
    <form method="get" action="/web/api/me/log/export" onsubmit={download}>
      <button type="submit" class="btn">{t('Télécharger mon journal (JSON)')}</button>
    </form>
  </div>
  {#if mine}
    <LogList read={page('/web/api/me/log')} onmeeting={show} opens={shared} projects />
  {/if}
</section>

<section class="section" aria-labelledby="shared">
  <h2 id="shared" tabindex="-1" bind:this={heading}>{t('Ce que vous avez partagé')}</h2>
  <p>{t('Vos réunions qui sont sur le serveur, et pour chacune qui l’a reçue, quand et par quoi. Une réunion est désignée par le début de son identifiant, jamais par son titre.')}</p>
  {#if open !== null}
    <p class="only">
      {t('Tout ce que le journal dit de la réunion {id}.', { id: short(open) })}
      <button type="button" class="btn sm" onclick={() => show(null)}>{t('Toutes vos réunions')}</button>
    </p>
    {#key open}
      <LogList read={page(`/web/api/me/meetings/${open}/log`)} via />
    {/key}
  {:else if meetings === null}
    <button type="button" class="btn" disabled={busy} onclick={() => show(null)}>{t('Afficher mes réunions partagées')}</button>
  {:else if meetings.length === 0}
    <p class="empty">{t('Aucune réunion que vous avez partagée n’est sur le serveur.')}</p>
  {:else}
    <div bind:this={list}>
      {#each projects as group (group.project.id)}
        <h3>{t('Projet : {name}', { name: called(group.project) })}</h3>
        <ul class="rows">
          {#each group.meetings as meeting (meeting.id)}
            <li tabindex="-1">
              <div class="what">
                <strong>{t('Réunion {id}', { id: short(meeting.id) })}</strong>
                <div class="meta">
                  {#if meeting.started_at}{t('Commencée le {date}', { date: moment(meeting.started_at) })} · {/if}
                  {t('Envoyée le {date}', { date: moment(meeting.sent_at) })}
                </div>
              </div>
              <button type="button" class="btn sm" aria-label={t('Qui l’a reçue : réunion {id}', { id: short(meeting.id) })} onclick={() => show(meeting.id)}>{t('Qui l’a reçue')}</button>
            </li>
          {/each}
        </ul>
      {/each}
    </div>
    {#if next !== null}
      <button type="button" class="btn more" disabled={busy} onclick={more}>{t('Voir la suite')}</button>
    {/if}
  {/if}
  {#if failure && failure.kind !== 'signed-out'}<Problem {failure} retry={() => load(meetings ? next : null)} />{/if}
</section>

<style>
  .does {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  h3 {
    margin: 16px 0 4px;
    font-size: var(--fs-body);
    overflow-wrap: anywhere;
  }
  strong {
    font-size: var(--fs-body);
  }
</style>
