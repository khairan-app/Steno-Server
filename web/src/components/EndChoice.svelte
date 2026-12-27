<script lang="ts">
  import { t } from '../from-app/i18n.svelte';
  import { dateValue, type End } from '../lib/ends';
  import type { Role } from '../lib/projects';

  let { end = $bindable(), role }: { end: End; role: Role } = $props();

  const today = new Date();
  const furthest = new Date(today.getFullYear() + 5, today.getMonth(), today.getDate());
</script>

{#if role === 'owner'}
  {#if end.was}<p>{t('La date de fin sera retirée : le rôle de propriétaire n’en a pas.')}</p>{/if}
{:else}
  <fieldset>
    <legend>{t('Fin du rôle')}</legend>
    <label><input type="radio" name="end" checked={!end.on} onchange={() => (end.on = false)} /> {t('Sans date de fin')}</label>
    <label><input type="radio" name="end" checked={end.on} onchange={() => (end.on = true)} /> {t('Jusqu’au')}</label>
    {#if end.on}
      <input class="input" type="date" aria-label={t('Dernier jour')} bind:value={end.date} min={dateValue(today)} max={dateValue(furthest)} required />
      <p class="quiet">{t('Ce jour compris. Personne n’est prévenu.')}</p>
    {/if}
  </fieldset>
{/if}

<style>
  fieldset {
    margin: 0;
    padding: 0;
    border: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 6px 16px;
    align-items: center;
  }
  legend {
    margin-bottom: 4px;
    color: var(--text);
    font-weight: 600;
  }
  label {
    display: flex;
    gap: 6px;
    align-items: center;
    min-height: 32px;
  }
  p {
    flex-basis: 100%;
    margin: 0;
  }
</style>
