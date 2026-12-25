import { get } from 'svelte/store'
import { tick } from 'svelte'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte'
import '@testing-library/jest-dom/vitest'
import DeskRoot from '../desk/DeskRoot.svelte'
import Dialog from '../desk/lk/Dialog.svelte'
import { LL } from '../i18n/i18n-svelte'
import { api, renewSession } from '../lib/api'
import { capabilitiesStore } from '../lib/capabilities.svelte'
import { servers, sessionOf } from '../lib/servers.svelte'
import { sessions } from '../lib/sessions'

vi.mock('../desk/Desk.svelte', async () => ({ default: (await import('./DeskStub.svelte')).default }))

// jsdom has no Web Animations API, which the transitions reach for.
Element.prototype.animate ??= function (this: Element) {
  return { cancel() {}, playState: 'idle' } as unknown as Animation
}

const ll = get(LL)
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status })

/// An agent that takes the tokens in [good], and signs in for `pw`.
function agent() {
  const good = new Set(['t1'])
  const asked: string[] = []
  const features = ['desk', 'session_renew']
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = url.replace(/^.*\/api\/v1/, '')
      const bearer = (init?.headers as Record<string, string> | undefined)?.Authorization?.slice(7) ?? ''
      if (path === '/health') return json({ status: 'healthy' })
      asked.push(`${path} ${bearer}`)
      if (path === '/login') {
        good.add('t2')
        return json({ token: 't2' })
      }
      if (!good.has(bearer)) return json({ error: 'unauthorized' }, 401)
      if (path === '/login/renew') {
        good.add('t1b')
        return json({ token: 't1b' })
      }
      if (path === '/capabilities') return json({ features })
      return json({ name: 'web' })
    }),
  )
  return { good, asked, features }
}

describe('a session', () => {
  let id: string

  beforeEach(() => {
    for (const s of [...servers.list]) servers.remove(s.id)
    servers.servedByAgent = false
    servers.add('https://a.example')
    id = servers.currentId
    servers.login('t1')
    capabilitiesStore.clear(id)
  })

  afterEach(() => {
    sessions.stop()
    vi.unstubAllGlobals()
  })

  const typed = () => screen.getByLabelText('typed') as HTMLInputElement
  const password = () => screen.findByLabelText(ll.password())

  it('that runs out keeps what was typed, under the lock screen, for the next one', async () => {
    const { good, asked } = agent()
    render(DeskRoot)
    await api.getSettings()
    await fireEvent.input(typed(), { target: { value: 'unsaved' } })

    good.clear()
    await expect(api.getSettings()).rejects.toMatchObject({ status: 401 })
    const field = await password()
    expect(typed().value).toBe('unsaved')
    expect(typed().dataset.locked).toBe('true')

    // What the desk still asks for does not reach the agent.
    const before = asked.length
    await expect(api.getSettings()).rejects.toMatchObject({ status: 401 })
    expect(asked).toHaveLength(before)

    await fireEvent.input(field, { target: { value: 'pw' } })
    await fireEvent.click(screen.getByRole('button', { name: (name) => name.startsWith(ll.signIn()) }))
    await waitFor(() => expect(typed().dataset.locked).toBe('false'))
    expect(typed().value).toBe('unsaved')
    await api.getSettings()
    expect(asked.at(-1)).toContain(' t2')
  })

  it('that was ended, or never was good, leaves no desk behind', async () => {
    const { good } = agent()
    render(DeskRoot)
    await api.getSettings()
    servers.logout(id)
    await password()
    expect(screen.queryByLabelText('typed')).toBeNull()

    // One kept in the tab from before, which the agent refuses at once.
    servers.login('stale')
    good.delete('stale')
    await tick()
    await expect(api.getSettings()).rejects.toMatchObject({ status: 401 })
    await tick()
    expect(screen.queryByLabelText('typed')).toBeNull()
  })

  it('in use is given a new token, and the desk goes on with it', async () => {
    const { asked, features } = agent()
    const kept = sessionOf(servers.current!)
    render(DeskRoot)
    await fireEvent.input(typed(), { target: { value: 'unsaved' } })
    await waitFor(() => expect(servers.current?.token).toBe('t1b'))
    expect(typed().value).toBe('unsaved')
    expect(kept.token).toBe('t1b')
    // Nor does a page load again or re-poll `/status` for a renewed token.
    await api.getSettings()
    expect(asked.filter((a) => a.startsWith('/custom-cmds'))).toHaveLength(1)
    expect(asked.filter((a) => a === '/status t1b')).toHaveLength(0)
    // What closes with the desk is still sent.
    servers.logout(id)
    expect(kept.token).toBe('t1b')

    // An agent without the endpoint is not asked for one.
    features.length = 0
    capabilitiesStore.clear(id)
    servers.login('t1')
    asked.length = 0
    await sessions.refresh()
    expect(asked.some((a) => a.startsWith('/capabilities'))).toBe(true)
    expect(asked.some((a) => a.startsWith('/login/renew'))).toBe(false)
  })

  it('signed in to anew is not given the token of the one before', async () => {
    agent()
    const renewing = renewSession(servers.current!)
    servers.login('t2')
    await renewing
    expect(servers.current?.token).toBe('t2')
  })

  it('does not keep expired state for background or switched-away servers and allows explicit logout', async () => {
    const { good } = agent()
    render(DeskRoot)
    await api.getSettings()
    await fireEvent.input(typed(), { target: { value: 'unsaved' } })

    // Add a second server B whose session expires in the background while A is mounted.
    servers.add('https://b.example')
    const idB = servers.currentId
    servers.select(id)
    servers.setSession(idB, 't1')
    const entryB = servers.list.find((s) => s.id === idB)!
    servers.answered(entryB)
    servers.expire(entryB)
    expect(servers.expired[idB]).toBeUndefined()

    // Expire mounted server A, then switch to B: A's expired marker is cleared.
    good.clear()
    await expect(api.getSettings()).rejects.toMatchObject({ status: 401 })
    expect(servers.expired[id]).toBe(true)
    servers.select(idB)
    await tick()
    expect(servers.expired[id]).toBeUndefined()
    expect(screen.queryByLabelText('typed')).toBeNull()

    // Back on A in single-server mode: explicit Log Out on LockScreen clears the kept desk.
    servers.remove(idB)
    servers.servedByAgent = true
    good.add('t1')
    servers.login('t1')
    await tick()
    await api.getSettings()
    good.clear()
    await expect(api.getSettings()).rejects.toMatchObject({ status: 401 })
    expect(typed()).toBeInTheDocument()
    await fireEvent.click(await screen.findByRole('button', { name: ll.deskLogOut() }))
    await tick()
    expect(screen.queryByLabelText('typed')).toBeNull()
  })

  it('skips redundant renewal for freshly issued JWTs, handles fast server clocks, and ignores stale answered calls after logout', async () => {
    const { good, asked } = agent()
    const nowSec = Math.floor(Date.now() / 1000)
    const freshJwt = `eyJhbGciOiJIUzI1NiJ9.${btoa(JSON.stringify({ iat: nowSec, exp: nowSec + 3600 })).replace(/=+$/, '')}.sig`
    good.add(freshJwt)
    servers.login(freshJwt)
    const staleEntry = { ...servers.current! }
    asked.length = 0
    await sessions.refresh()
    expect(asked.some((a) => a.startsWith('/login/renew'))).toBe(false)

    // A server clock ahead of the browser (negative age) must not block renewal forever.
    const aheadJwt = `eyJhbGciOiJIUzI1NiJ9.${btoa(JSON.stringify({ iat: nowSec + 1800, exp: nowSec + 5400 })).replace(/=+$/, '')}.sig`
    good.add(aheadJwt)
    servers.login(aheadJwt)
    asked.length = 0
    await sessions.refresh()
    expect(asked.some((a) => a.startsWith('/login/renew'))).toBe(true)

    // Logging out then receiving a late 200 on the old token must not resurrect `#answered`.
    servers.logout(id)
    servers.answered(staleEntry)
    servers.login('stale-token')
    servers.setMountedDesk(id)
    try {
      servers.expire(servers.current!)
      expect(servers.expired[id]).toBeUndefined()
      expect(servers.current?.token).toBeNull()
      // Sanity check: once a live token actually answers while the desk is mounted, expire() locks it.
      servers.login('live-token')
      servers.answered(servers.current!)
      servers.expire(servers.current!)
      expect(servers.expired[id]).toBe(true)
    } finally {
      servers.setMountedDesk(null)
    }
  })

  it('keeps LockScreen Escape and focusin from dismissing an underlying Dialog', async () => {
    const { good } = agent()
    const onclose = vi.fn()
    render(Dialog, { props: { open: true, title: 'Confirm', onclose } })
    render(DeskRoot)
    await api.getSettings()
    good.clear()
    await expect(api.getSettings()).rejects.toMatchObject({ status: 401 })
    const pwInput = await screen.findByPlaceholderText(ll.password())
    pwInput.focus()
    await fireEvent.keyDown(pwInput, { key: 'Escape' })
    await fireEvent.keyDown(document.body, { key: 'Escape' })
    expect(onclose).not.toHaveBeenCalled()
  })
})
