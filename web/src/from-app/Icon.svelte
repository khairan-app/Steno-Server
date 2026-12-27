<script lang="ts" module>
  // Line icons (24×24, rounded), in the style of the logo.
  const paths = {
    micoff: 'M12 3.5a2.8 2.8 0 0 1 2.8 2.8v5.4a2.8 2.8 0 0 1-5.6 0V6.3A2.8 2.8 0 0 1 12 3.5z M6.5 11.5a5.5 5.5 0 0 0 11 0 M12 17v3.5 M4 4l16 16',
    share: 'M12 4v11 M7.5 8.5 12 4l4.5 4.5 M5 13.5v6h14v-6',
    lock: 'M6.5 11h11v8.5h-11z M8.5 11V8a3.5 3.5 0 0 1 7 0v3',
    project: 'M4 8.5h16v11H4z M9 8.5V6a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2.5 M4 13.5h16',
    shield: 'M12 3.5l7 2.5v5.5c0 4.5-3 7.5-7 9-4-1.5-7-4.5-7-9V6z',
    user: 'M12 4a3.8 3.8 0 1 1 0 7.6A3.8 3.8 0 0 1 12 4z M5 20c.8-3.8 3.6-5.5 7-5.5s6.2 1.7 7 5.5',
    plus: 'M12 5v14 M5 12h14',
    chevron: 'M9 6l6 6-6 6',
    menu: 'M4 7h16 M4 12h16 M4 17h16',
  };
  export type IconName = keyof typeof paths;
</script>

<script lang="ts">
  let { name, size = 16 }: { name: IconName; size?: number } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={paths[name]} /></svg>

<style>
  svg {
    display: inline-block;
    flex: none;
  }
</style>
