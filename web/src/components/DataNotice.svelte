<script lang="ts">
  // What the server keeps about the people who use it, and who sees it. It informs: nothing is
  // ticked and nothing is agreed to. What it says is checked against docs/data-protection.md.
  import { t } from '../from-app/i18n.svelte';
  import { change } from '../lib/api';
  import { explain, type Failure } from '../lib/failure';
  import { session } from '../lib/session.svelte';

  /** `first`: shown of itself, until the person says they read it. */
  let { first = false }: { first?: boolean } = $props();

  let failure = $state<Failure | null>(null);

  async function read() {
    const answer = await change('POST', '/web/api/me/notice', {});
    if (!answer.ok) return void (failure = answer.failure);
    // Before the notice goes with its button: the page's heading takes the focus.
    document.querySelector<HTMLElement>('main h1')?.focus();
    if (session.me) session.me = { ...session.me, notice_read: true };
  }
</script>

<section class={first ? 'note first' : 'section'} aria-labelledby="data-notice">
  <h2 id="data-notice">{t('Ce que ce serveur garde et montre')}</h2>
  <p>
    {t('Ce que vous partagez est lu par les membres du projet, ceux d’aujourd’hui et ceux qui le deviendront, ajoutés par quelqu’un ou par un groupe de l’annuaire ; un administrateur ne le lit que s’il devient membre, et les membres le voient.')}
    {t('L’assistant IA que chaque membre a choisi peut le lire aussi, comme il lit ses propres réunions.')}
    {t('Les administrateurs voient les projets que vous lisez, par quel rôle ou quel groupe, et quand l’annuaire a dit vos groupes pour la dernière fois.')}
    {t('Sur la page des personnes, ils voient aussi le jour de votre dernière connexion, combien de vos ordinateurs et navigateurs sont connectés et, parmi les groupes qu’ils ont choisis, ceux dont vous faites partie.')}
    {t('Les personnes qui s’occupent de la machine du serveur peuvent accéder aux fichiers.')}
    {t('La taille de chaque réunion partagée est gardée : si une limite de place est fixée, ce que vous occupez n’est montré qu’à vous, et ce qu’un projet occupe à ses contributeurs, à ses propriétaires et aux administrateurs.')}
    {t('Le serveur compare les heures des réunions d’un même projet pour dire à l’application lesquelles sont la même ; chaque personne qui en a partagé une peut le corriger dans « Mon compte ».')}
  </p>
  <p>
    {t('Chaque réunion reçue par une application, comme chaque modèle de projet, est notée dans un journal, avec les connexions et les changements de droits : les administrateurs le lisent, et les propriétaires d’un projet ce qui concerne le leur.')}
    {t('Qui a partagé une réunion voit qui l’a reçue, et chacun trouve dans « Mon compte » ce que le journal dit de lui.')}
    {t('Ce journal est gardé un an, sauf si votre entreprise a réglé une autre durée.')}
  </p>
  <p>
    {t('Une réunion que vous avez partagée se retire depuis l’application Khairan, ou dans « Mon compte » tant que vous avez accès à son projet ; les propriétaires du projet peuvent aussi la retirer.')}
    {t('Une fois votre compte fermé, un administrateur peut retirer toutes les réunions que vous avez partagées, et effacer de votre compte votre nom et votre adresse.')}
    {t('À la synchronisation suivante, l’application de chacun supprime alors sa copie, mais pas sur un ordinateur qui ne se connecte plus au serveur, ni dans un fichier déjà exporté.')}
    {t('Une fois votre compte fermé, un propriétaire du projet peut aussi mettre à jour vos réunions, ou les déplacer dans un autre projet, dont les membres les liront.')}
  </p>
  <p>
    {t('Votre nom reste là où il a été écrit, par vous ou par quelqu’un d’autre : dans une réunion, dans le nom d’un projet ou dans son modèle (ses réglages et son contexte). Le fichier d’une réunion ou d’un modèle garde aussi un nom d’expéditeur, tel qu’il est écrit dans l’application.')}
    {t('Une réunion se corrige ou se retire. Un modèle reste sur le serveur jusqu’à ce qu’un propriétaire en envoie un autre, ou que le projet soit supprimé.')}
    {t('Les sauvegardes et les exports faits avant gardent aussi votre nom.')}
  </p>
  {#if first}
    <div class="end">
      <button type="button" class="btn primary" onclick={read}>{t('J’ai lu')}</button>
      <span class="quiet">{t('Vous pourrez relire ceci dans « Mon compte ».')}</span>
    </div>
    {#if failure && failure.kind !== 'signed-out'}<p class="problem" role="alert">{explain(failure)}</p>{/if}
  {/if}
</section>

<style>
  .first {
    display: grid;
    margin: 0 0 24px;
    max-width: 68ch;
  }
  .section > p,
  p {
    margin: 0 0 8px;
    text-wrap: pretty;
  }
  .end {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
  }
</style>
