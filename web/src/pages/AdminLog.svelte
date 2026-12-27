<script lang="ts">
  import { onMount, tick } from 'svelte';
  import AdminHead from '../components/AdminHead.svelte';
  import Dialog from '../components/Dialog.svelte';
  import LogList from '../components/LogList.svelte';
  import Problem from '../components/Problem.svelte';
  import { t, tn } from '../from-app/i18n.svelte';
  import { change, get, token } from '../lib/api';
  import { moment } from '../lib/dates';
  import type { Failure } from '../lib/failure';
  import { called, dayBounds, KINDS, kindName, refusedDownload, short, type LogPage } from '../lib/log';
  import { lookup } from '../lib/lookup.svelte';
  import type { Named, Who } from '../lib/projects';
  import { Remote } from '../lib/remote.svelte';
  import { recheck, session } from '../lib/session.svelte';

  const projects = new Remote<{ projects: Named[] }>('/web/api/admin/projects');

  // The choice of the form, and the one the list shows.
  let from = $state('');
  let until = $state('');
  let kind = $state('');
  let project = $state('');
  /** A project that is gone is not in the list of them: it is chosen from an event about it. */
  let chosen = $state.raw<Named | null>(null);
  let shown = $state.raw({ from: '', until: '', kind: '', project: '', meeting: '', asked: 0 });
  /** The person whose actions are shown instead of the log. */
  let person = $state.raw<Who | null>(null);
  let asked = $state.raw<Who | null>(null);
  let heading = $state<HTMLHeadingElement>();

  const options = $derived.by(() => {
    const all = projects.data?.projects ?? [];
    return chosen && !all.some((p) => p.id === chosen!.id) ? [...all, chosen] : all;
  });

  async function show(meeting = '') {
    person = null;
    shown = { from, until, kind, project, meeting, asked: shown.asked + 1 };
    await tick();
  }

  /** What was asked from an event: the list is another one, and the focus goes to its start. */
  async function onlyMeeting(meeting: string) {
    [from, until, kind, project] = ['', '', '', ''];
    await show(meeting);
    heading?.focus();
  }

  async function onlyProject(one: Named) {
    chosen = one;
    project = one.id;
    await show();
    heading?.focus();
  }

  async function lookUp() {
    person = asked;
    asked = null;
    shown = { ...shown, asked: shown.asked + 1 };
  }

  async function back() {
    await show();
    heading?.focus();
  }

  function read(before: string | null) {
    if (person) return change<LogPage>('POST', '/web/api/admin/log/person', { person: person.id, ...(before && { before }) });
    const { from, until, kind, project, meeting } = shown;
    const query = new URLSearchParams({
      ...dayBounds(from, until),
      ...(kind && { kind }),
      ...(project && { project }),
      ...(meeting && { meeting }),
      ...(before && { before }),
    });
    return get<LogPage>(`/web/api/admin/log?${query}`);
  }

  interface Verification {
    checked_at: string;
    events: number | null;
    broken_at: number | null;
  }
  const verification = new Remote<{ last: Verification | null }>('/web/api/admin/log/verification');
  let verifying = $state(false);
  let refused = $state<Failure | null>(null);

  async function verify() {
    verifying = true;
    refused = null;
    const answer = await change('POST', '/web/api/admin/log/verification', {});
    if (!answer.ok) refused = answer.failure;
    await verification.load();
    verifying = false;
  }

  /** The address the server sent a refused download back to, until another is asked. */
  let sentBack = $state(location.search);
  const refusal = $derived(refusedDownload(sentBack));

  let exportFrom = $state('');
  let exportUntil = $state('');

  /** A form, so that the browser writes the file as it comes. It carries the token of this moment. */
  async function download(event: SubmitEvent) {
    event.preventDefault();
    const form = event.currentTarget as HTMLFormElement;
    sentBack = '';
    if (!(await recheck())) return void (session.ended = true);
    const bounds = dayBounds(exportFrom, exportUntil);
    const set = (name: string, value = '') => ((form.elements.namedItem(name) as HTMLInputElement).value = value);
    set('csrf', token());
    set('from', bounds.from);
    set('until', bounds.until);
    form.submit();
  }

  onMount(() => {
    // Asked from the line of a person, on another page.
    [asked, lookup.person] = [lookup.person, null];
    if (lookup.kind) {
      [kind, lookup.kind] = [lookup.kind, ''];
      void show();
    }
    // Said once: a reload or a shared address says nothing of it.
    if (location.search) history.replaceState(history.state, '', location.pathname);
  });
</script>

<svelte:head><title>{t('Journal')} · {t('Administration')} · {session.server || 'Khairan'}</title></svelte:head>

<AdminHead title={t('Journal')} here="log" />

{#if refusal}
  <div class="note warn" role="alert"><p>{refusal}</p></div>
{/if}

<section class="section" aria-labelledby="events">
  <h2 id="events" tabindex="-1" bind:this={heading}>
    {person ? t('Tout ce qu’a fait {name}', { name: called(person) }) : t('Événements')}
  </h2>
  <p>{t('Qui a partagé, lu ou changé quoi, pour la sécurité et pour répondre à « qui a lu ceci ». Aucune réunion ne s’ouvre d’ici.')}</p>

  {#if person}
    <p><button type="button" class="btn" onclick={back}>{t('Revenir à tout le journal')}</button></p>
  {:else}
    <form class="choose" onsubmit={(e) => (e.preventDefault(), show(shown.meeting))}>
      <label>{t('Du')} <input class="input" type="date" bind:value={from} /></label>
      <label>{t('Au')} <input class="input" type="date" bind:value={until} /></label>
      <label>
        {t('Type')}
        <select class="input" bind:value={kind}>
          <option value="">{t('Tous les événements')}</option>
          {#each KINDS as one (one)}<option value={one}>{kindName(one)}</option>{/each}
        </select>
      </label>
      <label>
        {t('Projet')}
        <select class="input" bind:value={project}>
          <option value="">{t('Tous les projets')}</option>
          {#each options as one (one.id)}<option value={one.id}>{called(one)}</option>{/each}
        </select>
      </label>
      <button type="submit" class="btn">{t('Afficher')}</button>
    </form>
    {#if shown.meeting}
      <p class="only">
        {t('Tout ce que le journal dit de la réunion {id}.', { id: short(shown.meeting) })}
        <button type="button" class="btn sm" onclick={back}>{t('Toutes les réunions')}</button>
      </p>
    {/if}
  {/if}

  {#key shown.asked}
    <LogList {read} onmeeting={onlyMeeting} onproject={onlyProject} onperson={(one) => (asked = one)} />
  {/key}
</section>

<section class="section" aria-labelledby="chain">
  <h2 id="chain">{t('Vérification du journal')}</h2>
  <p>{t('Chaque événement est lié au précédent : un événement changé ou retiré se voit. Le serveur vérifie au démarrage et chaque jour.')}</p>
  {#if verification.failure}<Problem failure={verification.failure} retry={() => verification.load()} />{/if}
  {#if verification.data}
    {const last = $derived(verification.data.last)}
    <div role="status">
      {#if verifying}
        <p class="quiet">{t('Vérification en cours…')}</p>
      {:else if last === null}
        <p class="quiet">{t('Pas encore vérifié depuis le démarrage du serveur.')}</p>
      {:else if last.broken_at === null}
        <p>{tn(last.events ?? 0, 'Journal intact : {n} événement, vérifié le {date}.', 'Journal intact : {n} événements, vérifié le {date}.', { date: moment(last.checked_at) })}</p>
      {:else}
        <div class="note warn">
          <p>
            <strong>{t('L’événement numéro {number} ne concorde pas (vérifié le {date}).', { number: last.broken_at, date: moment(last.checked_at) })}</strong>
            {t('Le journal a été changé ou abîmé. Comparez-le avec vos téléchargements précédents et cherchez qui a eu accès à la machine du serveur : voir le guide d’exploitation, section 8.')}
          </p>
        </div>
      {/if}
    </div>
    <p><button type="button" class="btn" disabled={verifying} onclick={verify}>{t('Vérifier maintenant')}</button></p>
  {/if}
  {#if refused && refused.kind !== 'signed-out'}<Problem failure={refused} />{/if}
</section>

<section class="section" aria-labelledby="download">
  <h2 id="download">{t('Téléchargement')}</h2>
  <p>
    {t('Un fichier d’une ligne par événement, pour votre outil de suivi. Laissez les dates vides pour tout télécharger. Le téléchargement est inscrit dans le journal.')}
    {t('Le fichier est complet si sa dernière ligne contient « audit_exported » ; sinon il a été coupé.')}
  </p>
  <form class="choose" method="post" action="/web/api/admin/log/export" onsubmit={download}>
    <input type="hidden" name="csrf" />
    <input type="hidden" name="from" />
    <input type="hidden" name="until" />
    <label>{t('Du')} <input class="input" type="date" bind:value={exportFrom} /></label>
    <label>{t('Au')} <input class="input" type="date" bind:value={exportUntil} /></label>
    <button type="submit" class="btn">{t('Télécharger')}</button>
  </form>
</section>

{#if asked}
  <Dialog
    title={t('Voir tout ce qu’a fait {name} ?', { name: called(asked) })}
    confirm={t('Voir ses actions')}
    onconfirm={lookUp}
    onclose={() => (asked = null)}
  >
    <p>{t('Cette recherche sert lorsqu’un compte est peut-être entre de mauvaises mains. Elle n’est pas faite pour suivre le travail de quelqu’un.')}</p>
    <p>{t('Votre demande sera inscrite dans le journal, avec votre nom et celui de la personne.')}</p>
  </Dialog>
{/if}
