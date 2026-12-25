<script lang="ts">
  import { api } from '../lib/api'
  import type { ServerEntry } from '../lib/servers.svelte'

  /// The desk, for what `DeskRoot` does with one: something typed into it, and
  /// the server it was made for.
  const { entry, locked }: { entry: ServerEntry; locked: boolean } = $props()
  let typed = $state('')
  // As a page loads itself.
  $effect(() => {
    void api.getCustomCmds().catch(() => {})
  })
</script>

<input aria-label="typed" bind:value={typed} data-server={entry.id} data-locked={locked} />
