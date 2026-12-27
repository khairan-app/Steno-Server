<script lang="ts">
  import { t } from '../from-app/i18n.svelte';
  import { get } from '../lib/api';
  import { moment } from '../lib/dates';
  import { explain, type Failure } from '../lib/failure';
  import { sentence, type HistoryEvent } from '../lib/projects';
  import { tick, untrack } from 'svelte';

  let { base, changes }: { base: string; changes: number } = $props();

  let events = $state.raw<HistoryEvent[] | null>(null);
  let next = $state<number | null>(null);
  let failure = $state<Failure | null>(null);

  let list = $state<HTMLOListElement>();

  /** The button that brought older events may be gone with the last of them: the focus follows them. */
  async function older() {
    const first = events?.length ?? 0;
    await read(next);
    await tick();
    (list?.children[first] as HTMLElement | undefined)?.focus();
  }

  async function read(before: number | null = null) {
    const answer = await get<{ events: HistoryEvent[]; next: number | null }>(`${base}/history${before ? `?before=${before}` : ''}`);
    if (!answer.ok) return void (failure = answer.failure);
    failure = null;
    events = before ? [...(events ?? []), ...answer.data.events] : answer.data.events;
    next = answer.data.next;
  }

  // What was just changed belongs to a history that is already open.
  $effect(() => {
    if (changes) untrack(() => events && void read());
  });
</script>

<section class="section" aria-labelledby="history">
  <h2 id="history">{t('Historique')}</h2>
  <p>{t('Qui a ajouté, retiré ou changé quoi dans ce projet, du plus récent au plus ancien.')}</p>
  {#if events === null}
    <button type="button" class="btn" onclick={() => read()}>{t('Afficher l’historique')}</button>
  {:else}
    <ol class="rows" bind:this={list}>
      {#each events as event, i (i)}
        <li tabindex="-1">
          <div class="what">
            <bdi>{sentence(event)}</bdi>
            <div class="meta">
              <time datetime={event.at}>{moment(event.at)}</time>
              {#if event.by_administrator}· {t('en tant qu’administrateur')}{/if}
            </div>
          </div>
        </li>
      {/each}
    </ol>
    {#if next !== null}
      <button type="button" class="btn more" onclick={older}>{t('Voir plus ancien')}</button>
    {/if}
  {/if}
  {#if failure && failure.kind !== 'signed-out'}<p class="problem" role="alert">{explain(failure)}</p>{/if}
</section>

<style>
  .what {
    overflow-wrap: anywhere;
    font-size: var(--fs-body);
  }
</style>
