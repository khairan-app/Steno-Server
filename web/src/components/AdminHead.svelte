<script lang="ts">
  import { t } from '../from-app/i18n.svelte';
  import { arrival } from '../lib/router.svelte';

  let { title, here }: { title: string; here: 'people' | 'projects' | 'log' } = $props();
</script>

<p class="eyebrow">{t('Administration')}</p>
<h1 tabindex="-1" use:arrival>{title}</h1>
<p class="note">{t('En tant qu’administrateur, vous gérez les personnes et les projets. Ce rôle ne vous ouvre aucune réunion.')}</p>
<nav aria-label={t('Administration')}>
  <a href="/admin/people" aria-current={here === 'people' ? 'page' : undefined}>{t('Personnes')}</a>
  <a href="/admin/projects" aria-current={here === 'projects' ? 'page' : undefined}>{t('Projets')}</a>
  <a href="/admin/log" aria-current={here === 'log' ? 'page' : undefined}>{t('Journal')}</a>
</nav>

<style>
  nav {
    display: flex;
    gap: 4px;
    margin-top: 20px;
    border-bottom: 1px solid var(--line-strong);
  }
  a {
    padding: 8px 12px;
    text-decoration: none;
    font-size: var(--fs-body);
    font-weight: 500;
    color: var(--text-2);
    border-bottom: 2px solid transparent;
    margin-bottom: -1px;
  }
  a[aria-current='page'] {
    color: var(--accent-text);
    border-bottom-color: var(--accent);
    font-weight: 600;
  }
</style>
