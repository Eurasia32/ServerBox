/// Keeps the sessions this tab holds from running out while it is in use: a
/// token is good for an hour, and an agent with `session_renew` gives a new one
/// for it, for as long as the session itself lasts.

import { renewSession } from './api'
import { capabilitiesStore } from './capabilities.svelte'
import { EachServer } from './eachServer'
import { servers, type ServerEntry } from './servers.svelte'

/// Several tries within a token's hour.
const INTERVAL_MS = 15 * 60_000
/// Avoid hammering `/login/renew` on rapid tab switches right after login or renewal.
const MIN_RENEW_AGE_MS = 10 * 60_000
const renewedAt = new Map<string, number>()

function jwtIssuedAtMs(token: string): number | null {
  const parts = token.split('.')
  if (parts.length !== 3) return null
  try {
    const b64 = parts[1].replace(/-/g, '+').replace(/_/g, '/')
    const pad = b64.length % 4 === 0 ? '' : '='.repeat(4 - (b64.length % 4))
    const payload = JSON.parse(atob(b64 + pad)) as { iat?: unknown }
    return typeof payload.iat === 'number' && Number.isFinite(payload.iat) ? payload.iat * 1000 : null
  } catch {
    return null
  }
}

function isFreshToken(server: ServerEntry): boolean {
  if (!server.token) return false
  // Check our local renewal timestamp first so client/server clock skew never
  // breaks throttling or blocks renewal.
  const seen = renewedAt.get(`${server.id}\0${server.url}\0${server.token}`)
  if (seen !== undefined) {
    const seenAge = Date.now() - seen
    return seenAge >= 0 && seenAge < MIN_RENEW_AGE_MS
  }
  const iatMs = jwtIssuedAtMs(server.token)
  if (iatMs === null) return false
  const age = Date.now() - iatMs
  // Require non-negative age: if the agent's clock is ahead of the browser,
  // allow renewal rather than skipping forever.
  return age >= 0 && age < MIN_RENEW_AGE_MS
}

export const sessions = new EachServer(
  INTERVAL_MS,
  () => servers.list.filter((server) => server.token),
  async (server, signal) => {
    if (isFreshToken(server)) return
    await capabilitiesStore.ensure(server.id)
    if (!capabilitiesStore.byServer[server.id]?.features?.includes('session_renew')) return
    await renewSession(server, signal)
    const current = servers.list.find((s) => s.id === server.id)
    if (current?.token && current.url === server.url) {
      if (renewedAt.size >= 64) renewedAt.clear()
      renewedAt.set(`${current.id}\0${current.url}\0${current.token}`, Date.now())
    }
  },
)
