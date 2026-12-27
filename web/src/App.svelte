<script lang="ts">
  import Problem from './components/Problem.svelte';
  import Shell from './components/Shell.svelte';
  import { t } from './from-app/i18n.svelte';
  import { followLink, router } from './lib/router.svelte';
  import { routeOf } from './lib/routes';
  import { session, start } from './lib/session.svelte';
  import Account from './pages/Account.svelte';
  import AdminRules from './pages/AdminRules.svelte';
  import AdminGroups from './pages/AdminGroups.svelte';
  import AdminLog from './pages/AdminLog.svelte';
  import AdminPeople from './pages/AdminPeople.svelte';
  import AdminProjects from './pages/AdminProjects.svelte';
  import NotFound from './pages/NotFound.svelte';
  import Project from './pages/Project.svelte';
  import Projects from './pages/Projects.svelte';
  import SignIn from './pages/SignIn.svelte';
  import Preferences from './Preferences.svelte';

  const route = $derived(routeOf(router.path));
  void start();
</script>

<svelte:window onclick={(e) => session.status === 'in' && followLink(e)} />

{#if session.status === 'in'}
  <Shell>
    {#key router.path}
      {#if route.page === 'projects'}<Projects />
      {:else if route.page === 'project'}<Project id={route.id} />
      {:else if route.page === 'account'}<Account />
      {:else if route.page === 'admin-people'}<AdminPeople />
      {:else if route.page === 'admin-projects'}<AdminProjects />
      {:else if route.page === 'admin-groups'}<AdminGroups />
      {:else if route.page === 'admin-rules'}<AdminRules />
      {:else if route.page === 'admin-log'}<AdminLog />
      {:else}<NotFound />{/if}
    {/key}
  </Shell>
{:else}
  <div class="outside">
    <main>
      {#if session.status === 'out'}
        <SignIn />
      {:else if session.status === 'unreachable'}
        <div class="alone"><Problem page failure={{ kind: 'failed' }} retry={start} /></div>
      {:else}
        <p class="quiet" role="status">{t('Chargement…')}</p>
      {/if}
    </main>
    <footer><Preferences /></footer>
  </div>
{/if}

<style>
  .outside {
    min-height: 100dvh;
    display: grid;
    grid-template-rows: 1fr auto;
    justify-items: center;
    padding: 24px 20px;
    gap: 24px;
  }
  main {
    align-self: center;
    width: 100%;
    display: grid;
    justify-items: center;
  }
  .alone {
    max-width: 480px;
  }
</style>
