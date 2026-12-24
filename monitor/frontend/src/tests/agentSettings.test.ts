/// The Agent's settings pages when what is stored cannot be read: nothing on them
/// may write what was never read over it.

import { get } from 'svelte/store'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte'
import '@testing-library/jest-dom/vitest'
import AgentMcpPage from '../desk/apps/settings/AgentMcpPage.svelte'
import AgentMemoryPage from '../desk/apps/settings/AgentMemoryPage.svelte'
import AgentPermissionsPage from '../desk/apps/settings/AgentPermissionsPage.svelte'
import AgentProviderPage from '../desk/apps/settings/AgentProviderPage.svelte'
import { LL } from '../i18n/i18n-svelte'
import type { McpView } from '../lib/agentApi'
import { servers } from '../lib/servers.svelte'

const agentApi = vi.hoisted(() => ({
  settings: vi.fn(),
  models: vi.fn(),
  mcp: vi.fn(),
  saveMcp: vi.fn(),
  mcpSignIn: vi.fn(),
  permissions: vi.fn(),
  memory: vi.fn(),
  memoryFile: vi.fn(),
}))
vi.mock('../lib/agentApi', async (importOriginal) => ({ ...(await importOriginal<typeof import('../lib/agentApi')>()), agentApi }))

const ll = get(LL)
const down = () => Promise.reject(new Error('unreachable'))

const mcp = (error?: string): McpView =>
  ({
    servers: [{ id: 'home', name: 'Home', url: 'https://h/mcp', enabled: true, headers: ['Authorization'] }],
    status: [{ id: 'home', connected: !error, tools: [], error }],
    apps: [],
    signedIn: [],
  }) as unknown as McpView

beforeEach(() => {
  vi.clearAllMocks()
  servers.list = [{ id: 'local', url: 'https://agent', token: 't' }]
  servers.currentId = 'local'
})

afterEach(() => vi.useRealTimers())

describe('a page whose settings could not be read', () => {
  const pages = [
    ['MCP servers', agentApi.mcp, () => render(AgentMcpPage, { onback: vi.fn() }), () => agentApi.mcp.mockResolvedValue(mcp())],
    [
      'permissions',
      agentApi.permissions,
      () => render(AgentPermissionsPage, { onback: vi.fn() }),
      () =>
        agentApi.permissions.mockResolvedValue({
          permissions: { defaultMode: 'manual', disableBypass: true, rules: { allow: [], ask: [], deny: ['rm *'] }, autoMode: {} },
          defaults: { environment: [], allow: [], soft_deny: [], hard_deny: [] },
        }),
    ],
    [
      'a memory file',
      agentApi.memoryFile,
      () => render(AgentMemoryPage, { file: 'notes.md', onback: vi.fn(), onopen: vi.fn() }),
      () => agentApi.memoryFile.mockResolvedValue({ path: 'notes.md', content: 'kept' }),
    ],
    [
      'a provider',
      agentApi.settings,
      () => render(AgentProviderPage, { provider: 'custom', onback: vi.fn(), onopen: vi.fn() } as never),
      null,
    ],
  ] as const

  it.each(pages)('%s: says why, and offers nothing to save', async (_name, read, show, back) => {
    read.mockImplementation(down)
    show()
    expect(await screen.findByText(/unreachable/)).toBeInTheDocument()
    expect(screen.queryByRole('textbox')).toBeNull()
    expect(screen.queryByRole('button', { name: ll.save() })).toBeNull()
    expect(screen.queryByRole('button', { name: ll.settingsAgentMcpAdd() })).toBeNull()

    if (!back) return
    back()
    await fireEvent.click(screen.getByRole('button', { name: ll.refresh() }))
    await waitFor(() => expect(screen.getAllByRole('textbox').length).toBeGreaterThan(0))
  })
})

describe('a sign-in to an MCP server', () => {
  it('is asked about no more once its page is closed', async () => {
    vi.useFakeTimers()
    vi.spyOn(window, 'open').mockReturnValue(null)
    agentApi.mcp.mockResolvedValue(mcp('needsSignIn'))
    agentApi.mcpSignIn.mockResolvedValue({ authorizeUrl: 'https://auth/authorize' })
    const { unmount } = render(AgentMcpPage, { onback: vi.fn() })
    await vi.advanceTimersByTimeAsync(0)
    await fireEvent.click(screen.getByRole('button', { name: ll.settingsAgentMcpSignIn() }))
    await vi.advanceTimersByTimeAsync(3500)
    expect(agentApi.mcp).toHaveBeenCalledTimes(2)

    unmount()
    await vi.advanceTimersByTimeAsync(60_000)
    expect(agentApi.mcp).toHaveBeenCalledTimes(2)
  })
})
