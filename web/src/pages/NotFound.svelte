<script lang="ts">
  import { t } from '../from-app/i18n.svelte';
  import Logo from '../from-app/Logo.svelte';

  $effect(() => {
    document.title = `${t('Page introuvable')} · Khairan`;
  });
</script>

<div class="card">
  <span class="mark"><Logo size={32} /></span>
  <h1>{t('Page introuvable')}</h1>
  <p>{t('Cette adresse ne mène à rien sur ce serveur. Elle a peut-être été recopiée en partie.')}</p>
  <a class="btn" href="/">{t('Aller à l’accueil')}</a>
</div>

<style>
  .card {
    max-width: 420px;
    display: grid;
    justify-items: center;
    gap: 12px;
    text-align: center;
  }
  .mark {
    color: var(--accent-text);
  }
  p {
    color: var(--text-2);
    font-size: var(--fs-body);
    margin-bottom: 8px;
  }
</style>
