/// Per-server capabilities cache — platform-only, doesn't change between
/// samples, so this fetches once per authenticated server (not polled) and
/// is shared between the lock screen (every entry's OS icon), the desk's app
/// availability and the Status app's card gating.

import { getCapabilitiesFor } from './api'
import { servers } from './servers.svelte'
import type { Capabilities } from '../types'

class CapabilitiesStore {
  /// undefined = not fetched yet (or not authenticated); a failed fetch
  /// leaves it undefined too, so the next ensure() call retries
  byServer = $state<Record<string, Capabilities | undefined>>({})

  async ensure(id: string) {
    if (this.byServer[id] !== undefined) return
    await this.refresh(id)
  }

  /// [ensure], asked again until the agent has answered. For what is decided
  /// once by them: a request that was lost says nothing about the agent.
  async settle(id: string, signal: AbortSignal) {
    let wait = 1000
    while (!signal.aborted && this.byServer[id] === undefined) {
      if ((await this.refresh(id)) !== 'lost') return
      await new Promise((r) => setTimeout(r, wait))
      wait = Math.min(15_000, wait * 2)
    }
  }

  /// Reads them again, keeping the cached answer until the new one arrives —
  /// what is drawn from them (the dock, an app's actions) does not blink.
  ///
  /// `lost` when the agent did not get to answer: not reached, a proxy in its
  /// place, or a session over until the next sign-in.
  async refresh(id: string): Promise<'lost' | void> {
    const entry = servers.list.find((s) => s.id === id)
    if (!entry?.token) return
    try {
      this.byServer[id] = await getCapabilitiesFor(entry)
    } catch (e) {
      // Keeps any cached value (or undefined on first fetch) so callers can retry.
      const status = (e as { status?: number } | null)?.status
      if (status === undefined || status === 401 || status >= 500) return 'lost'
    }
  }

  /// Drops a cached entry, e.g. after logout/URL change invalidates it
  clear(id: string) {
    delete this.byServer[id]
  }
}

export const capabilitiesStore = new CapabilitiesStore()
