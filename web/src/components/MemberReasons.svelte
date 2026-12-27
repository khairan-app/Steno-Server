<script lang="ts">
  // The reasons of one member, asked for when the line is opened.
  import { t } from '../from-app/i18n.svelte';
  import type { Reason } from '../lib/access';
  import { Remote } from '../lib/remote.svelte';
  import Problem from './Problem.svelte';
  import ReasonList from './ReasonList.svelte';

  let { path, self }: { path: string; self: boolean } = $props();

  // svelte-ignore state_referenced_locally
  const why = new Remote<{ reasons: Reason[] }>(path);
</script>

<div class="opened">
  {#if why.failure}<Problem failure={why.failure} retry={() => why.load()} />{/if}
  {#if why.data}
    <ReasonList reasons={why.data.reasons} {self} />
  {:else if !why.failure}
    <p class="quiet" role="status">{t('Chargement…')}</p>
  {/if}
</div>
