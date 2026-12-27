<script lang="ts">
  // What the person's shared meetings take, of the limit the operator set. Told to them alone, and
  // not shown when no limit is set.
  import { t } from '../from-app/i18n.svelte';
  import { Remote } from '../lib/remote.svelte';
  import { size } from '../lib/size';
  import Problem from './Problem.svelte';

  const mine = new Remote<{ storage: { bytes: number; limit: number } | null }>('/web/api/me/storage');
</script>

{#if mine.failure}<Problem failure={mine.failure} retry={() => mine.load()} />{/if}
{#if mine.data?.storage}
  {const storage = $derived(mine.data.storage)}
  <section class="section" aria-labelledby="storage">
    <h2 id="storage">{t('Place occupée')}</h2>
    <p>{t('Les réunions que vous avez partagées occupent {held} sur {limit}, tous projets confondus.', { held: size(storage.bytes), limit: size(storage.limit) })}</p>
    <p>{t('Un partage qui dépasserait cette limite est refusé, et rien n’est supprimé. Retirer une réunion fait de la place.')}</p>
  </section>
{/if}
