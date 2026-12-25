/// Keeps the sessions this tab holds from running out while it is in use: a
/// token is good for an hour, and an agent with `session_renew` gives a new one
/// for it, for as long as the session itself lasts.

import { renewSession } from './api'
import { capabilitiesStore } from './capabilities.svelte'
import { EachServer } from './eachServer'
import { servers } from './servers.svelte'

/// Several tries within a token's hour.
const INTERVAL_MS = 15 * 60_000

export const sessions = new EachServer(
  INTERVAL_MS,
  () => servers.list.filter((server) => server.token),
  async (server, signal) => {
    await capabilitiesStore.ensure(server.id)
    if (!capabilitiesStore.byServer[server.id]?.features?.includes('session_renew')) return
    await renewSession(server, signal)
  },
)
