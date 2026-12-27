<script lang="ts">
  import { i18n, setLang, t, type LangPref } from './from-app/i18n.svelte';
  import { savedTheme, setTheme, type Theme } from './theme';

  let theme = $state<Theme>(savedTheme());
</script>

<div class="preferences">
  <label>
    <span>{t('Langue')}</span>
    <select class="input" value={i18n.pref} onchange={(e) => setLang(e.currentTarget.value as LangPref)}>
      <option value="auto">{t('Langue du navigateur')}</option>
      <option value="fr" lang="fr">Français</option>
      <option value="en" lang="en">English</option>
    </select>
  </label>
  <label>
    <span>{t('Apparence')}</span>
    <select class="input" bind:value={theme} onchange={() => setTheme(theme)}>
      <option value="auto">{t('Comme le système')}</option>
      <option value="light">{t('Clair')}</option>
      <option value="dark">{t('Sombre')}</option>
    </select>
  </label>
</div>

<style>
  .preferences {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 12px 20px;
    color: var(--text-2);
    font-size: var(--fs-meta);
  }
  label {
    display: flex;
    align-items: center;
    gap: 8px;
  }
</style>
