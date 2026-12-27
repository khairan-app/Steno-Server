<script lang="ts">
  import { t } from '../from-app/i18n.svelte';
  import { roleCan, roleName, ROLES, type Role } from '../lib/projects';

  let { role = $bindable() }: { role: Role } = $props();
</script>

<fieldset>
  <legend class="sr-only">{t('Rôle')}</legend>
  {#each ROLES as choice (choice)}
    <label>
      <input type="radio" name="role" value={choice} bind:group={role} />
      <span><strong>{roleName(choice)}</strong><br />{roleCan(choice)}</span>
    </label>
  {/each}
</fieldset>

<style>
  fieldset {
    margin: 0;
    padding: 0;
    border: 0;
    display: grid;
    gap: 4px;
  }
  label {
    display: flex;
    gap: 10px;
    align-items: baseline;
    padding: 8px 10px;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
  }
  label:has(:checked) {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  strong {
    color: var(--text);
  }
</style>
