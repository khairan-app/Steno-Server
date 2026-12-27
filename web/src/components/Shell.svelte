<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon, { type IconName } from '../from-app/Icon.svelte';
  import { t, tk } from '../from-app/i18n.svelte';
  import Logo from '../from-app/Logo.svelte';
  import { explain, type Failure } from '../lib/failure';
  import { notice } from '../lib/notice.svelte';
  import { router } from '../lib/router.svelte';
  import { session, signOut } from '../lib/session.svelte';
  import DataNotice from './DataNotice.svelte';
  import Ended from './Ended.svelte';

  let { children }: { children: Snippet } = $props();

  let open = $state(false);
  let menu: HTMLButtonElement;
  let refused = $state<Failure | null>(null);

  const links = $derived(
    (
      [
        { path: '/', label: tk('Projets'), icon: 'project', here: !router.administering && (router.path === '/' || router.path.startsWith('/projects/')) },
        { path: '/account', label: tk('Mon compte'), icon: 'user', here: router.path === '/account' },
        { path: '/admin', label: tk('Administration'), icon: 'shield', here: router.administering || router.path.startsWith('/admin'), admin: true },
      ] satisfies { path: string; label: string; icon: IconName; here: boolean; admin?: boolean }[]
    ).filter((link) => !link.admin || session.me?.role === 'admin'),
  );

  // A page chosen: the menu has done its work.
  $effect(() => {
    void router.path;
    open = false;
  });

  function escape(event: KeyboardEvent) {
    if (event.key !== 'Escape' || !open) return;
    open = false;
    menu.focus();
  }

  async function leave() {
    if (!(await signOut())) refused = { kind: 'failed' };
  }
</script>

<svelte:window onkeydown={escape} />

<a class="skip" href="#content" data-load>{t('Aller au contenu')}</a>
<div class="shell">
  <header>
    <div class="brand">
      <Logo size={22} />
      <span class="server"><bdi title={session.server}>{session.server || 'Khairan'}</bdi></span>
      <button type="button" class="menu" bind:this={menu} aria-expanded={open} aria-controls="menu" onclick={() => (open = !open)}>
        <Icon name="menu" size={18} /> {t('Menu')}
      </button>
    </div>
    <div class={['drawer', { open }]} id="menu">
      <nav aria-label={t('Navigation principale')}>
        <ul>
          {#each links as link (link.path)}
            <li>
              <a href={link.path} aria-current={link.here ? 'page' : undefined}><Icon name={link.icon} /> {t(link.label)}</a>
            </li>
          {/each}
        </ul>
      </nav>
      <div class="person">
        <span class="who"><bdi title={session.me?.name}>{session.me?.name}</bdi></span>
        <button type="button" onclick={leave}>{t('Se déconnecter')}</button>
      </div>
    </div>
  </header>
  <main id="content">
    {#if session.ended}<Ended />{/if}
    {#if refused}<p class="note warn" role="alert">{explain(refused)}</p>{/if}
    <!-- Until the person says they read it, on every page but the one that holds it. -->
    {#if session.me && !session.me.notice_read && router.path !== '/account'}<DataNotice first />{/if}
    {@render children()}
  </main>
</div>
<div class="toast" role="status">{#if notice.text}<p>{notice.text}</p>{/if}</div>

<style>
  .skip {
    position: absolute;
    left: -999px;
  }
  .skip:focus {
    left: 8px;
    top: 8px;
    z-index: 3;
    padding: 6px 10px;
    background: var(--surface);
    border-radius: var(--radius);
  }
  .shell {
    min-height: 100dvh;
    display: grid;
    grid-template-columns: 232px minmax(0, 1fr);
    /* The column keeps its colour below the part that stays in view. */
    background: linear-gradient(to right, var(--side-3) 232px, transparent 232px);
  }
  header {
    position: sticky;
    top: 0;
    height: 100dvh;
    display: flex;
    flex-direction: column;
    gap: 20px;
    padding: 20px 12px 16px;
    background: var(--side-bg);
    color: var(--side-text);
    min-width: 0;
  }
  header :global(:focus-visible) {
    outline-color: var(--side-accent);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 8px;
    font-size: var(--fs-h3);
    font-weight: 600;
    min-width: 0;
  }
  .server,
  .who {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
  .drawer {
    flex: 1;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    gap: 16px;
    min-height: 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: 2px;
  }
  nav a {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px;
    border-radius: var(--radius);
    text-decoration: none;
    font-size: var(--fs-body);
    font-weight: 500;
    border: 1px solid transparent;
  }
  nav a:hover {
    background: var(--side-hover);
  }
  nav a[aria-current='page'] {
    background: var(--side-active);
    border-color: var(--side-line);
  }
  .person {
    display: grid;
    gap: 6px;
    padding: 12px 8px 0;
    border-top: 1px solid var(--side-line);
    min-width: 0;
  }
  .person button,
  .menu {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 28px;
    padding: 0 10px;
    border: 1px solid var(--side-line);
    border-radius: var(--radius);
    background: transparent;
    color: var(--side-text);
    font: inherit;
  }
  .person button {
    justify-self: start;
    margin-left: -2px;
  }
  .person button:hover,
  .menu:hover {
    background: var(--side-hover);
  }
  .menu {
    display: none;
  }
  main {
    width: 100%;
    max-width: 920px;
    padding: 32px 40px 64px;
    min-width: 0;
  }
  .toast {
    position: fixed;
    bottom: 16px;
    left: 0;
    right: 0;
    display: flex;
    justify-content: center;
    pointer-events: none;
    padding: 0 16px;
  }
  .toast p {
    padding: 10px 16px;
    border-radius: 999px;
    background: var(--text);
    color: var(--bg);
    box-shadow: var(--shadow);
    font-size: var(--fs-body);
  }
  /* A phone: a bar and a menu, not a squeezed column. */
  @media (max-width: 760px) {
    .shell {
      grid-template-columns: minmax(0, 1fr);
      grid-template-rows: auto 1fr;
      background: none;
    }
    header {
      position: static;
      height: auto;
      gap: 0;
      padding: 10px 12px;
    }
    .server {
      flex: 1;
    }
    .menu {
      display: inline-flex;
      margin-left: auto;
      min-height: 34px;
      font-size: var(--fs-ui);
    }
    .drawer {
      display: none;
    }
    .drawer.open {
      display: flex;
      padding-top: 12px;
    }
    main {
      padding: 20px 16px 64px;
    }
  }
</style>
