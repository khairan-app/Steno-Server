<script lang="ts">
  // « Ma trace »: what the log says of the person who asks, and who received what they shared, which
  // they may withdraw. Each part is read when it is opened.
  import { onMount, tick } from 'svelte';
  import { t } from '../from-app/i18n.svelte';
  import { change, get } from '../lib/api';
  import { moment } from '../lib/dates';
  import type { Failure } from '../lib/failure';
  import { called, refusedDownload, short, type LogEvent, type LoggedMeeting, type LogPage } from '../lib/log';
  import { announce } from '../lib/notice.svelte';
  import type { Named } from '../lib/projects';
  import { recheck, session } from '../lib/session.svelte';
  import Dialog from './Dialog.svelte';
  import LogList from './LogList.svelte';
  import Problem from './Problem.svelte';
  import SameMeeting from './SameMeeting.svelte';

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

  /** The meeting opened as the server holds it now, `null` once it is gone. */
  let opened = $state.raw<Meeting | null>(null);

  const one = (id: string) => get<Meeting>(`/web/api/me/meetings/${id}`);

  async function show(meeting: string | null) {
    open = meeting;
    opened = null;
    failure = null;
    if (meeting === null && meetings === null) await load();
    await tick();
    heading?.focus();
    if (meeting === null) return;
    const answer = await one(meeting);
    if (open !== meeting) return;
    if (answer.ok) opened = answer.data;
    else if (answer.failure.kind !== 'not-found') failure = answer.failure;
  }

  /** The server names no project that the person is no member of: they cannot withdraw from it. */
  const isMember = (meeting: Meeting) => meeting.project.name !== '';

  /** The meeting the question is about. */
  let asked = $state.raw<Meeting | null>(null);
  let refused = $state<Failure | null>(null);

  function ask(meeting: Meeting) {
    refused = null;
    asked = meeting;
  }

  async function withdraw() {
    const { id, project } = asked!;
    const answer = await change('DELETE', `/web/api/me/meetings/${id}`);
    if (answer.ok) return gone(id, t('La réunion a été retirée.'));
    if (answer.failure.kind !== 'not-found') return void (refused = answer.failure);
    // Gone, or the person left its project since the page was read.
    const still = await one(id);
    if (!still.ok) {
      if (still.failure.kind === 'not-found') return gone(id, t('Cette réunion n’est plus sur le serveur.'));
      return void (refused = still.failure);
    }
    if (isMember(still.data)) return void (refused = answer.failure);
    meetings = meetings?.map((m) => (m.project.id === project.id ? { ...m, project: still.data.project } : m)) ?? null;
    if (opened) opened = still.data;
    asked = null;
    announce(t('Vous n’êtes plus membre de ce projet. La réunion y reste.'));
    // Its button went: the line has the focus, or the heading in the page of the meeting.
    await focusLine(open === null ? (meetings?.findIndex((m) => m.id === id) ?? -1) : -1);
  }

  /** The line at `index`, else the section's heading. */
  async function focusLine(index: number) {
    await tick();
    // After the dialog gave the focus back, which some browsers do at the next frame.
    await new Promise(requestAnimationFrame);
    const line = index < 0 ? undefined : list?.querySelectorAll('li')[index];
    (line ?? heading)?.focus();
  }

  /** The line goes, and the focus goes to the one that took its place. */
  async function gone(id: string, said: string) {
    const at = meetings?.findIndex((m) => m.id === id) ?? -1;
    meetings = meetings?.filter((m) => m.id !== id) ?? null;
    asked = null;
    open = null;
    opened = null;
    announce(said);
    // Not the whole list when what was read of it is gone and more is left.
    if (meetings === null || (meetings.length === 0 && next !== null)) await load(next);
    await focusLine(at);
  }

  /** A meeting of an event that the person shared: only those open. */
  const shared = (event: LogEvent, meeting: LoggedMeeting) =>
    meeting.shared_by?.id === session.me?.id || (event.action === 'meeting_withdrawn' && event.by?.id === session.me?.id);

  /** How many times something was said of the meeting opened: each is an event of its log. */
  let saidOfIt = $state(0);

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
      {#if opened && isMember(opened)}
        {const meeting = $derived(opened)}
        <button type="button" class="btn sm danger" aria-label={t('Retirer la réunion {id}', { id: short(meeting.id) })} onclick={() => ask(meeting)}>{t('Retirer')}</button>
      {/if}
    </p>
    {#if opened && !isMember(opened)}
      <p class="meta">{t('Vous n’êtes plus membre de ce projet : un de ses propriétaires peut retirer la réunion.')}</p>
    {/if}
    {#if opened && isMember(opened)}
      {#key open}
        <SameMeeting meeting={open} onsaid={() => (saidOfIt += 1)} />
      {/key}
    {/if}
    {#key `${open} ${saidOfIt}`}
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
                {#if !isMember(meeting)}
                  <div class="meta">{t('Vous n’êtes plus membre de ce projet : un de ses propriétaires peut retirer la réunion.')}</div>
                {/if}
              </div>
              <div class="does">
                <button type="button" class="btn sm" aria-label={t('Qui l’a reçue : réunion {id}', { id: short(meeting.id) })} onclick={() => show(meeting.id)}>{t('Qui l’a reçue')}</button>
                {#if isMember(meeting)}
                  <button type="button" class="btn sm danger" aria-label={t('Retirer la réunion {id}', { id: short(meeting.id) })} onclick={() => ask(meeting)}>{t('Retirer')}</button>
                {/if}
              </div>
            </li>
          {/each}
        </ul>
      {/each}
    </div>
    {#if next !== null}
      <button type="button" class="btn more" disabled={busy} onclick={more}>{t('Voir la suite')}</button>
    {/if}
  {/if}
  {#if failure && failure.kind !== 'signed-out'}<Problem {failure} retry={() => (open === null ? load(meetings ? next : null) : show(open))} />{/if}
</section>

{#if asked}
  <Dialog
    title={t('Retirer la réunion {id} ?', { id: short(asked.id) })}
    confirm={t('Retirer la réunion')}
    danger
    failure={refused}
    onconfirm={withdraw}
    onclose={() => (asked = null)}
  >
    <p>
      {t('Réunion {id}', { id: short(asked.id) })} · {t('Projet : {name}', { name: called(asked.project) })} ·
      {asked.started_at ? t('Commencée le {date}', { date: moment(asked.started_at) }) : t('Envoyée le {date}', { date: moment(asked.sent_at) })}
    </p>
    <p>{t('Elle disparaît du serveur. À leur prochaine synchronisation, elle disparaît aussi des ordinateurs qui l’ont reçue.')}</p>
    <p>{t('Ce qui a été exporté reste. Votre réunion reste sur votre ordinateur.')}</p>
    <p>{t('Pour la partager à nouveau, passez par l’application Khairan.')}</p>
  </Dialog>
{/if}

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
