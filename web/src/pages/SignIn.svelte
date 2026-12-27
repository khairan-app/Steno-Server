<script lang="ts">
  import Icon, { type IconName } from '../from-app/Icon.svelte';
  import { t, tk } from '../from-app/i18n.svelte';
  import Logo from '../from-app/Logo.svelte';

  /** What the server calls itself: a name from outside, shown as text only. */
  let name = $state('');
  fetch('/api/v1/server', { credentials: 'same-origin' })
    .then((answer) => (answer.ok ? answer.json() : null))
    .then((server: { name?: unknown } | null) => {
      if (typeof server?.name === 'string') name = server.name;
    })
    // Without its name the page still says what this is, and the button still works.
    .catch(() => {});

  $effect(() => {
    document.title = `${t('Connexion')} · ${name || 'Khairan'}`;
  });

  const facts: { icon: IconName; title: string; text: string }[] = [
    { icon: 'micoff', title: tk('Jamais de son'), text: tk('L’enregistrement et l’audio restent sur l’ordinateur de chacun.') },
    {
      icon: 'share',
      title: tk('Seulement ce qui est partagé'),
      text: tk('Une réunion arrive ici quand quelqu’un la partage depuis l’application Khairan.'),
    },
    { icon: 'lock', title: tk('Réservé aux membres'), text: tk('Les réunions d’un projet sont ouvertes à ses membres.') },
  ];
</script>

<div class="card">
  <section class="door">
    <p class="product"><Logo size={22} /> <span>Khairan</span></p>
    <p class="kind">{t('Serveur de réunions')}</p>
    <h1><bdi title={name}>{name || 'Khairan'}</bdi></h1>
    <p class="lead">{t('Retrouvez les comptes rendus de réunion que vos collègues ont choisi de partager, projet par projet.')}</p>
    <a class="btn primary lg" href="/sign-in?to=%2F">{t('Se connecter')}</a>
    <p class="hint">{t('Avec le compte de votre entreprise : aucun nouveau mot de passe.')}</p>
  </section>

  <aside aria-labelledby="holds">
    <h2 id="holds">{t('Ce que contient ce serveur')}</h2>
    <ul>
      {#each facts as fact (fact.title)}
        <li>
          <span class="mark"><Icon name={fact.icon} size={18} /></span>
          <div>
            <h3>{t(fact.title)}</h3>
            <p>{t(fact.text)}</p>
          </div>
        </li>
      {/each}
    </ul>
    <p class="host">{t('Hébergé par votre entreprise.')}</p>
  </aside>
</div>

<style>
  .card {
    width: 100%;
    max-width: 860px;
    display: grid;
    grid-template-columns: minmax(0, 1.1fr) minmax(0, 1fr);
    background: var(--surface);
    border: 1px solid var(--line-strong);
    border-radius: 16px;
    overflow: hidden;
  }
  .door {
    display: flex;
    flex-direction: column;
    justify-content: center;
    padding: 40px;
    min-width: 0;
  }
  .product {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 32px;
    color: var(--accent-text);
    font-size: var(--fs-h3);
    font-weight: 600;
  }
  .kind {
    color: var(--text-2);
    font-size: var(--fs-body);
  }
  /* A name may be anything, and very long: one line, cut at the card's width. */
  h1 {
    font-size: 28px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .lead {
    text-wrap: pretty;
    margin: 12px 0 24px;
    font-size: var(--fs-body);
    color: var(--text-2);
  }
  .hint {
    text-wrap: balance;
    margin-top: 10px;
    color: var(--text-3);
    font-size: var(--fs-meta);
    text-align: center;
  }
  aside {
    padding: 40px 32px;
    background: var(--side-bg);
    color: var(--side-text);
  }
  h2 {
    font-size: var(--fs-h3);
    margin-bottom: 20px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 18px;
  }
  li {
    display: flex;
    gap: 12px;
  }
  .mark {
    color: var(--side-accent);
    padding-top: 1px;
  }
  h3 {
    font-size: var(--fs-body);
  }
  li p {
    color: var(--side-text-2);
  }
  .host {
    margin-top: 24px;
    padding-top: 16px;
    border-top: 1px solid var(--side-line);
    color: var(--side-text-2);
    font-size: var(--fs-meta);
  }
  @media (max-width: 720px) {
    .card {
      grid-template-columns: minmax(0, 1fr);
      max-width: 460px;
    }
    .door,
    aside {
      padding: 28px 24px;
    }
  }
</style>
