<script lang="ts">
  import { t } from '../from-app/i18n.svelte';
  import { day } from '../lib/dates';
  import { Remote } from '../lib/remote.svelte';
  import { arrival } from '../lib/router.svelte';

  let { title, here }: { title: string; here: 'people' | 'projects' | 'groups' | 'rules' | 'log' } = $props();

  // What the server says of itself. Without an answer the page does its work all the same.
  const server = new Remote<{ version: string; built_at: string | null; older_than_set: boolean }>('/web/api/admin/server');
</script>

<p class="eyebrow">{t('Administration')}</p>
<h1 tabindex="-1" {@attach arrival}>{title}</h1>
<p class="note">{t('En tant qu’administrateur, vous gérez les personnes et les projets. Ce rôle ne vous ouvre aucune réunion.')}</p>
{#if server.data}
  {const { version, built_at, older_than_set } = $derived(server.data)}
  <p class="version">
    {built_at ? t('Version {version}, construite le {date}.', { version, date: day(built_at) }) : t('Version {version}, date de construction inconnue.', { version })}
  </p>
  {#if older_than_set && built_at}
    <div class="note warn">
      <p>
        <strong>{t('Cette version a été construite le {date}. Vérifiez s’il en existe une plus récente.', { date: day(built_at) })}</strong>
        {t('Où regarder : les versions publiées de khairan-server et ses avis de sécurité, dont le guide d’exploitation donne les adresses (section 6).')}
        {t('Ce serveur n’a rien demandé à internet : il compare seulement cette date à la durée réglée par votre entreprise.')}
      </p>
    </div>
  {/if}
{/if}
<nav aria-label={t('Administration')}>
  <a href="/admin/people" aria-current={here === 'people' ? 'page' : undefined}>{t('Personnes')}</a>
  <a href="/admin/projects" aria-current={here === 'projects' ? 'page' : undefined}>{t('Projets')}</a>
  <a href="/admin/groups" aria-current={here === 'groups' ? 'page' : undefined}>{t('Groupes')}</a>
  <a href="/admin/rules" aria-current={here === 'rules' ? 'page' : undefined}>{t('Règles')}</a>
  <a href="/admin/log" aria-current={here === 'log' ? 'page' : undefined}>{t('Journal')}</a>
</nav>

<style>
  .version {
    margin-top: 8px;
    color: var(--text-2);
    font-size: var(--fs-meta);
  }
  nav {
    display: flex;
    flex-wrap: wrap;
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
  /* The five tabs on one line of a phone. */
  @media (max-width: 520px) {
    a {
      padding: 8px 6px;
    }
  }
  a[aria-current='page'] {
    color: var(--accent-text);
    border-bottom-color: var(--accent);
    font-weight: 600;
  }
</style>
