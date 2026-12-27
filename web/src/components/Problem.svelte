<script lang="ts">
  import { t } from '../from-app/i18n.svelte';
  import { explain, type Failure } from '../lib/failure';
  import { arrival } from '../lib/router.svelte';

  /** `page`: the whole page is this, so it needs a heading. */
  let { failure, retry, page = false }: { failure: Failure; retry?: () => void; page?: boolean } = $props();
</script>

{#if page}
  <h1 tabindex="-1" {@attach arrival}>{failure.kind === 'not-found' ? t('Page introuvable') : t('Impossible d’afficher cette page')}</h1>
{/if}
<div class="note warn" role="alert">
  <p>{explain(failure)}</p>
  {#if retry && failure.kind !== 'not-found' && failure.kind !== 'forbidden'}
    <button type="button" class="btn" onclick={retry}>{t('Réessayer')}</button>
  {/if}
  {#if page}<a class="btn" href="/">{t('Aller à mes projets')}</a>{/if}
</div>
