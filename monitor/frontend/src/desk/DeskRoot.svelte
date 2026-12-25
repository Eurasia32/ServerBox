<script lang="ts">
  import { onDestroy, onMount, untrack } from 'svelte'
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
    servers.setMountedDesk(null)
  })

  // Keep `servers` informed of which desk is actually mounted so only an active
  // desk is preserved under the lock screen on expiry.
  $effect(() => {
    const mountedId = servers.current && servers.authenticated && !away ? servers.current.id : null
    servers.setMountedDesk(mountedId)
  })

  // A session that ended (a 401, a logout) is the lock screen.
  $effect(() => {
    if (!servers.signedIn) locked = true
  })

  // Key on signed-in presence via `$derived` (value-equality gated in Svelte 5)
  // so silent token renewal never triggers redundant `/status` polls.
  const sessionKey = $derived(servers.list.map((s) => `${s.id}:${s.url}:${Boolean(s.token)}`).join(','))
  const clearCapsKey = $derived(
    servers.list
      .filter((s) => !s.token && !servers.expired[s.id])
      .map((s) => s.id)
      .join(','),
  )

  $effect(() => {
    void sessionKey
    untrack(() => void serverNames.refresh())
  })

  $effect(() => {
    const ids = clearCapsKey ? clearCapsKey.split(',') : []
    untrack(() => {
      for (const id of ids) capabilitiesStore.clear(id)
    })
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
        servers.setMountedDesk(null)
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
