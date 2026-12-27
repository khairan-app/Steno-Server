<script lang="ts">
  import NotFound from './pages/NotFound.svelte';
  import Preferences from './Preferences.svelte';
  import SignIn from './pages/SignIn.svelte';

  // Two pages so far: the address decides once, and every link loads the page anew.
  const home = location.pathname === '/';
</script>

<div class="page">
  <main>
    {#if home}<SignIn />{:else}<NotFound />{/if}
  </main>
  <footer><Preferences /></footer>
</div>

<style>
  .page {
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
</style>
