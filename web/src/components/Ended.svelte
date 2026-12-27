<script lang="ts">
  // The session ended under an open page. Signing in again opens beside it, so that nothing typed
  // here is lost.
  import { t } from '../from-app/i18n.svelte';
  import { signInAddress } from '../lib/routes';
  import { recheck } from '../lib/session.svelte';

  let still = $state(false);
  const again = async () => (still = !(await recheck()));
</script>

<div class="note warn" role="alert">
  <p>
    <strong>{t('Votre connexion a pris fin.')}</strong>
    {t('Ce que vous avez saisi reste sur cette page : reconnectez-vous dans un nouvel onglet, puis revenez ici.')}
    {#if still}<br />{t('Vous n’êtes pas encore reconnecté.')}{/if}
  </p>
  <a class="btn primary" href={signInAddress(location.pathname)} target="_blank">{t('Se reconnecter')}</a>
  <button type="button" class="btn" onclick={again}>{t('C’est fait')}</button>
</div>
