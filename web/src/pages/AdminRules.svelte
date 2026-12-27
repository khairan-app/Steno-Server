<script lang="ts">
  import AdminHead from '../components/AdminHead.svelte';
  import Problem from '../components/Problem.svelte';
  import { t } from '../from-app/i18n.svelte';
  import { lookup } from '../lib/lookup.svelte';
  import { announce } from '../lib/notice.svelte';
  import { Remote } from '../lib/remote.svelte';
  import { RULES, ruleSentence, type ServerRules } from '../lib/rules';
  import { session } from '../lib/session.svelte';

  const rules = new Remote<ServerRules>('/web/api/admin/rules');

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      announce(t('Les réglages d’équipe ont été copiés.'));
    } catch {
      announce(t('La copie n’a pas fonctionné : sélectionnez le texte.'));
    }
  }
</script>

<svelte:head><title>{t('Règles')} · {t('Administration')} · {session.server || 'Khairan'}</title></svelte:head>

<AdminHead title={t('Règles')} here="rules" />

<p class="section">
  {t('Ces règles sont écrites dans le fichier de configuration du serveur : la personne qui fait fonctionner le serveur les change, cette page ne les change pas.')}
  {t('Au redémarrage qui suit, un changement est noté dans le journal, sauf celui du délai d’ancienneté d’une version.')}
  <a href="/admin/log" onclick={() => (lookup.kind = 'administration')}>{t('Voir le journal de l’administration')}</a>
</p>

{#if rules.failure}<Problem failure={rules.failure} retry={() => rules.load()} />{/if}
{#if rules.data === null}
  {#if !rules.failure}<p class="quiet section" role="status">{t('Chargement…')}</p>{/if}
{:else}
  {const data = $derived(rules.data)}
  <ul class="rows">
    {#each RULES.filter((rule) => rule.name !== 'team_settings') as rule (rule.name)}
      <li>
        <div class="what">
          <p>{ruleSentence(rule.name, data)}</p>
          <code>{rule.key}</code>
        </div>
      </li>
    {/each}
  </ul>

  <section class="section" aria-labelledby="team-settings">
    <h2 id="team-settings">{t('Réglages d’équipe')}</h2>
    <p>{ruleSentence('team_settings', data)}</p>
    <code>policy.team_settings_file</code>
    {#if data.team_settings}
      {const { text, left_out } = $derived(data.team_settings)}
      <!-- Outside data: shown as text. It scrolls inside itself, so the keyboard can reach it. -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <pre tabindex="0" role="region" aria-label={t('Texte des réglages d’équipe')}>{text}</pre>
      <button type="button" class="btn" onclick={() => copy(text)}>{t('Copier')}</button>
      {#if left_out.length}
        <p>{t('Laissé de côté : {keys}. Le serveur ne change jamais combien de temps un ordinateur garde les choses.', { keys: left_out.join(', ') })}</p>
      {/if}
    {/if}
  </section>
{/if}

<style>
  .section > button + p {
    margin-top: 12px;
  }
  .what p {
    margin: 0 0 2px;
    text-wrap: pretty;
  }
  code {
    color: var(--text-2);
    font-size: var(--fs-meta);
    overflow-wrap: anywhere;
  }
  pre {
    max-height: 20rem;
    overflow: auto;
    margin: 12px 0 8px;
    padding: 12px 16px;
    background: var(--surface);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-lg);
    font-size: var(--fs-meta);
  }
</style>
