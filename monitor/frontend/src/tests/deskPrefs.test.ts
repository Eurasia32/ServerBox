/// The desk's preferences against a storage that fails, is slow, or tells of
/// this desk's own save: what is stored is only ever what the person chose.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { DeskPrefs, defaults } from '../desk/prefs.svelte'
import type { DeskPreferences } from '../desk/deskApi'
import { BrowserStorage } from '../desk/storage'

const STORED: DeskPreferences = {
  ...defaults(),
  accent: '#dc2626',
  dock: ['serverbox.files', 'acme.notes'],
  background_denied: ['acme.notes'],
}

/// The account's desk, kept as the agent keeps it.
class Agent extends BrowserStorage {
  stored: DeskPreferences = structuredClone(STORED)
  saves: DeskPreferences[] = []
  down = false
  /// Held open, each until called.
  loads: (() => void)[] | null = null
  slow: (() => void)[] | null = null

  constructor() {
    super('prefs-test')
  }

  override async load() {
    if (this.down) throw new Error('unreachable')
    const preferences = structuredClone(this.stored)
    if (this.loads) await new Promise<void>((resolve) => this.loads!.push(resolve))
    return { preferences, wallpaperSha: null, onboarded: true }
  }

  override async savePreferences(p: DeskPreferences) {
    if (this.down) throw new Error('unreachable')
    if (this.slow) await new Promise<void>((resolve) => this.slow!.push(resolve))
    this.saves.push(p)
    this.stored = structuredClone(p)
  }
}

describe('desk preferences', () => {
  let agent: Agent
  let prefs: DeskPrefs

  beforeEach(() => {
    vi.useFakeTimers()
    agent = new Agent()
    prefs = new DeskPrefs(agent)
  })

  afterEach(() => {
    prefs.close()
    vi.useRealTimers()
  })

  it('never stores the defaults over a desk that could not be read', async () => {
    agent.down = true
    await prefs.load()
    expect(prefs.loaded).toBe(true)

    prefs.pin('acme.greeter')
    await vi.advanceTimersByTimeAsync(20_000)
    expect(agent.stored).toEqual(STORED)

    // Reachable again: what was done meanwhile is done to the stored desk.
    agent.down = false
    await vi.advanceTimersByTimeAsync(6_000)
    expect(agent.stored).toEqual({ ...STORED, dock: [...STORED.dock, 'acme.greeter'] })
    expect(prefs.value).toEqual(agent.stored)
  })

  it('keeps a change made while its own last save is being read back', async () => {
    await prefs.load()
    prefs.update({ accent: '#16a34a' })
    await vi.advanceTimersByTimeAsync(600)
    expect(agent.saves).toHaveLength(1)

    // The agent tells every tab of the save, this one too.
    agent.loads = []
    const echo = prefs.load()
    await vi.advanceTimersByTimeAsync(0)
    prefs.unpin('serverbox.files')
    agent.loads.shift()!()
    agent.loads = null
    await echo
    expect(prefs.value.dock).toEqual(['acme.notes'])

    await vi.advanceTimersByTimeAsync(600)
    expect(agent.stored).toEqual({ ...STORED, accent: '#16a34a', dock: ['acme.notes'] })
  })

  it('reads again when a save landed while it read', async () => {
    await prefs.load()
    agent.loads = []
    prefs.update({ accent: '#16a34a' })
    const before = prefs.load()
    await vi.advanceTimersByTimeAsync(600)
    expect(agent.saves).toHaveLength(1)
    agent.loads.shift()!()
    await vi.advanceTimersByTimeAsync(0)
    expect(agent.loads).toHaveLength(1)
    agent.loads.shift()!()
    agent.loads = null
    await before
    expect(prefs.value.accent).toBe('#16a34a')
  })

  it('stores what was changed behind a slow save when the desk closes', async () => {
    await prefs.load()
    agent.slow = []
    prefs.update({ accent: '#16a34a' })
    await vi.advanceTimersByTimeAsync(600)
    prefs.unpin('serverbox.files')
    await vi.advanceTimersByTimeAsync(600)
    expect(agent.slow).toHaveLength(1)
    prefs.close()

    agent.slow.shift()!()
    agent.slow = null
    await vi.advanceTimersByTimeAsync(0)
    expect(agent.stored).toEqual({ ...STORED, accent: '#16a34a', dock: ['acme.notes'] })
    expect(agent.saves).toHaveLength(2)
  })

  it('makes a change on what another browser stored', async () => {
    await prefs.load()
    prefs.setBackground('acme.greeter', false)
    prefs.addIcon({ kind: 'app', app_id: 'acme.greeter', label: '', col: null, row: null })
    agent.stored = { ...STORED, dock: ['serverbox.terminal'], background_denied: [] }
    await prefs.load()
    await vi.advanceTimersByTimeAsync(600)
    expect(agent.stored.dock).toEqual(['serverbox.terminal'])
    expect(agent.stored.background_denied).toEqual(['acme.greeter'])
    expect(agent.stored.icons.map((i) => i.app_id)).toEqual(['serverbox.files', 'serverbox.terminal', 'acme.greeter'])
  })
})
