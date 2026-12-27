<script lang="ts">
  import AccessList from '../components/AccessList.svelte';
  import DataNotice from '../components/DataNotice.svelte';
  import Dialog from '../components/Dialog.svelte';
  import MyStorage from '../components/MyStorage.svelte';
  import MyTrace from '../components/MyTrace.svelte';
  import Problem from '../components/Problem.svelte';
  import { t } from '../from-app/i18n.svelte';
  import { change } from '../lib/api';
  import { moment } from '../lib/dates';
  import type { Failure } from '../lib/failure';
  import { announce } from '../lib/notice.svelte';
  import { Remote } from '../lib/remote.svelte';
  import { arrival } from '../lib/router.svelte';
  import { session, signOut } from '../lib/session.svelte';
  import Preferences from '../Preferences.svelte';

  interface Connected {
    id: string;
    created_at: string;
    last_seen_at: string;
  }
  type Browser = Connected & { ends_at: string; current: boolean };
  type Device = Connected & { name: string };

  const list = new Remote<{ sessions: Browser[]; devices: Device[] }>('/web/api/sessions');

  let asked = $state<{ kind: 'sessions'; it: Browser } | { kind: 'devices'; it: Device } | null>(null);
  let failure = $state<Failure | null>(null);

  async function end() {
    if (!asked) return;
    if (asked.kind === 'sessions' && asked.it.current) {
      if (!(await signOut())) failure = { kind: 'failed' };
      return;
    }
    const answer = await change('DELETE', `/web/api/${asked.kind}/${asked.it.id}`);
    // Already gone is what was asked for.
    if (!answer.ok && answer.failure.kind !== 'not-found') return void (failure = answer.failure);
    announce(t('Déconnexion faite.'));
    await list.load();
    asked = null;
  }
</script>

<svelte:head><title>{t('Mon compte')} · {session.server || 'Khairan'}</title></svelte:head>

<h1 tabindex="-1" {@attach arrival}>{t('Mon compte')}</h1>
<p class="lead"><bdi>{session.me?.name}</bdi> · {session.me?.role === 'admin' ? t('Administrateur') : t('Membre')}</p>

{#if list.failure}<Problem failure={list.failure} retry={() => list.load()} />{/if}
{#if list.data === null}
  {#if !list.failure}<p class="quiet section" role="status">{t('Chargement…')}</p>{/if}
{:else}
  <section class="section" aria-labelledby="browsers">
    <h2 id="browsers">{t('Navigateurs connectés')}</h2>
    <p>{t('Les navigateurs où vous êtes connecté à ce serveur. Déconnectez celui que vous ne reconnaissez pas.')}</p>
    <ul class="rows">
      {#each list.data.sessions as browser (browser.id)}
        <li>
          <div class="what">
            <span class="title-line">
              <strong>{t('Connecté le {date}', { date: moment(browser.created_at) })}</strong>
              {#if browser.current}<span class="badge">{t('Ce navigateur')}</span>{/if}
            </span>
            <div class="meta">
              {t('Dernière activité le {date}', { date: moment(browser.last_seen_at) })} · {t('Prend fin au plus tard le {date}', { date: moment(browser.ends_at) })}
            </div>
          </div>
          <button type="button" class="btn sm danger" aria-label={t('Déconnecter le navigateur connecté le {date}', { date: moment(browser.created_at) })} onclick={() => ((asked = { kind: 'sessions', it: browser }), (failure = null))}>{t('Déconnecter')}</button>
        </li>
      {/each}
    </ul>
  </section>

  <section class="section" aria-labelledby="devices">
    <h2 id="devices">{t('Appareils connectés')}</h2>
    <p>{t('Les ordinateurs dont l’application Khairan est connectée à votre compte.')}</p>
    {#if list.data.devices.length === 0}
      <p class="empty">{t('Aucun appareil connecté. Pour en connecter un, ajoutez ce serveur dans les réglages de l’application Khairan.')}</p>
    {:else}
      <ul class="rows">
        {#each list.data.devices as device (device.id)}
          <li>
            <div class="what">
              <bdi class="name" title={device.name}>{device.name || t('Appareil sans nom')}</bdi>
              <div class="meta">
                {t('Connecté le {date}', { date: moment(device.created_at) })} · {t('Dernière activité le {date}', { date: moment(device.last_seen_at) })}
              </div>
            </div>
            <button type="button" class="btn sm danger" aria-label={t('Déconnecter {name}', { name: device.name })} onclick={() => ((asked = { kind: 'devices', it: device }), (failure = null))}>{t('Déconnecter')}</button>
          </li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}

<section class="section" aria-labelledby="access">
  <h2 id="access">{t('Les projets que vous lisez, et pourquoi')}</h2>
  <AccessList path="/web/api/me/access" self />
</section>

<MyStorage />

<MyTrace />

<DataNotice />

<section class="section" aria-labelledby="display">
  <h2 id="display">{t('Affichage')}</h2>
  <div class="choices"><Preferences /></div>
</section>

{#if asked}
  <Dialog
    title={asked.kind === 'devices' ? t('Déconnecter cet appareil ?') : t('Déconnecter ce navigateur ?')}
    confirm={t('Déconnecter')}
    danger
    {failure}
    onconfirm={end}
    onclose={() => (asked = null)}
  >
    {#if asked.kind === 'devices'}
      <p><strong><bdi>{asked.it.name}</bdi></strong></p>
      <p>{t('L’application Khairan de cet appareil devra se connecter à nouveau. Rien n’est supprimé sur l’ordinateur.')}</p>
    {:else if asked.it.current}
      <p>{t('C’est le navigateur que vous utilisez : vous reviendrez à la page de connexion.')}</p>
    {:else}
      <p>{t('Ce navigateur devra se connecter à nouveau.')}</p>
    {/if}
  </Dialog>
{/if}

<style>
  .choices {
    display: flex;
    margin-top: 8px;
  }
  .choices :global(.preferences) {
    justify-content: flex-start;
  }
  strong {
    font-size: var(--fs-body);
  }
</style>
