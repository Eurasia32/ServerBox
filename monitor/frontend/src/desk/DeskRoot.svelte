<script lang="ts">
  import { onDestroy, onMount } from 'svelte'
  import { capabilitiesStore } from '../lib/capabilities.svelte'
  import { health } from '../lib/health.svelte'
  import { serverNames } from '../lib/serverNames.svelte'
  import { servers } from '../lib/servers.svelte'
  import { sessions } from '../lib/sessions'
  import Desk from './Desk.svelte'
  import LockScreen from './lock/LockScreen.svelte'
  import './desk.css'

  /// The panel: one server's desk, and the lock screen over it.
  ///
  /// As on a Mac with several accounts: locking keeps the desk underneath as
  /// it is, and so does a session that runs out: what was being typed is there
  /// after the sign-in. Choosing another server on the lock screen is switching
  /// to its desk, and this one goes (its windows are kept by its own agent).

  let locked = $state(!servers.signedIn)
  /// The desk was left (Disconnect): not drawn, its session kept, until a
  /// server is chosen on the lock screen.
  let away = $state(false)

  onMount(() => {
    // Before the pollers: the list may still hold the assumed same-origin
    // entry, and on a static host there is nothing there to poll.
    void servers.confirmSameOrigin()
    health.start()
    serverNames.start()
    sessions.start()
  })
  onDestroy(() => {
    health.stop()
    serverNames.stop()
    sessions.stop()
  })

  // A session that ended (a 401, a logout) is the lock screen.
  $effect(() => {
    if (!servers.signedIn) locked = true
  })

  // Names and capabilities as soon as a session exists, not at the next poll.
  $effect(() => {
    servers.list.map((s) => s.token).join(',')
    void serverNames.refresh()
    for (const s of servers.list) if (!s.token && !servers.expired[s.id]) capabilitiesStore.clear(s.id)
  })

  function unlock(serverId: string) {
    servers.select(serverId)
    locked = false
    away = false
  }

  function switchTo(serverId: string) {
    servers.select(serverId)
    if (!servers.signedIn) locked = true
  }
</script>

{#if servers.current && servers.authenticated && !away}
  {#key servers.current.id}
    <Desk
      entry={servers.current}
      {locked}
      onlock={() => (locked = true)}
      ondisconnect={() => {
        away = true
        locked = true
      }}
      onswitch={switchTo}
    />
  {/key}
{/if}
{#if locked || !servers.signedIn}
  <LockScreen onunlock={unlock} />
{/if}
