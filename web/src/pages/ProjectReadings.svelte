<script lang="ts">
  // « Who read this »: the part of the audit log an owner is shown, about their project.
  import { tick } from 'svelte';
  import LogList from '../components/LogList.svelte';
  import { t } from '../from-app/i18n.svelte';
  import { get } from '../lib/api';
  import { dayBounds, short, type LogPage } from '../lib/log';

  let { base }: { base: string } = $props();

  let from = $state('');
  let until = $state('');
  /** `null` until asked for. `asked` makes each asking a new list, the same choice too. */
  let shown = $state.raw<{ from: string; until: string; meeting: string | null; asked: number } | null>(null);
  let heading = $state<HTMLHeadingElement>();

  function show(meeting: string | null = null) {
    shown = { from, until, meeting, asked: (shown?.asked ?? 0) + 1 };
  }

  async function only(meeting: string | null) {
    show(meeting);
    await tick();
    heading?.focus();
  }

  function read(before: string | null) {
    const { from, until, meeting } = shown!;
    // One meeting: everything about it. Otherwise who received which.
    const query = new URLSearchParams({ ...dayBounds(from, until), ...(meeting ? { meeting } : { kind: 'reading' }), ...(before && { before }) });
    return get<LogPage>(`${base}/log?${query}`);
  }
</script>

<section class="section" aria-labelledby="readings">
  <h2 id="readings" tabindex="-1" bind:this={heading}>{t('Lectures')}</h2>
  <p>{t('Qui a reçu quelle réunion de ce projet, et quand. Une réunion est désignée par le début de son identifiant, jamais par son titre.')}</p>
  {#if shown === null}
    <button type="button" class="btn" onclick={() => show()}>{t('Afficher les lectures')}</button>
  {:else}
    <form class="choose" onsubmit={(e) => (e.preventDefault(), show(shown?.meeting))}>
      <label>{t('Du')} <input class="input" type="date" bind:value={from} /></label>
      <label>{t('Au')} <input class="input" type="date" bind:value={until} /></label>
      <button type="submit" class="btn">{t('Afficher')}</button>
    </form>
    {#if shown.meeting}
      <p class="only">
        {t('Tout ce que le journal dit de la réunion {id}.', { id: short(shown.meeting) })}
        <button type="button" class="btn sm" onclick={() => only(null)}>{t('Toutes les réunions')}</button>
      </p>
    {/if}
    {#key shown.asked}
      <LogList {read} onmeeting={only} />
    {/key}
  {/if}
</section>
