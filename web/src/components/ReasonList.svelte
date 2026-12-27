<script lang="ts">
  import { reasonText, type Reason } from '../lib/access';

  let { reasons, self = false }: { reasons: Reason[]; self?: boolean } = $props();
</script>

<ul>
  {#each reasons as reason (reason.group?.id ?? '')}
    <li><bdi>{reasonText(reason, self)}</bdi></li>
  {/each}
</ul>

<style>
  ul {
    margin: 4px 0 0;
    padding-left: 18px;
    overflow-wrap: anywhere;
  }
</style>
