/// The open task's reply field: what is sent goes to the task it was written
/// for, whichever is open by then, and a key is taken only when it is for it.

import { get } from 'svelte/store'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen } from '@testing-library/svelte'
import '@testing-library/jest-dom/vitest'
import { LL } from '../i18n/i18n-svelte'
import type { Flow, FlowDetail } from '../lib/agentApi'

function flow(id: string, status: Flow['status'] = 'running'): Flow {
  return {
    id,
    title: `Task ${id}`,
    status,
    line: '',
    areas: [],
    mode: 'manual',
    createdAt: '2026-10-09T00:00:00Z',
    updatedAt: '2026-10-09T00:00:00Z',
    startedAt: null,
    finishedAt: null,
    waiting: null,
  }
}

const detailOf = (id: string): FlowDetail => ({ flow: flow(id), entries: [], pending: null, output: null })

const agentApi = vi.hoisted(() => ({
  list: vi.fn(),
  detail: vi.fn(),
  events: vi.fn(),
  reply: vi.fn(),
  answer: vi.fn(),
  upload: vi.fn(),
  discard: vi.fn(),
}))
vi.mock('../lib/agentApi', async (importOriginal) => ({ ...(await importOriginal<typeof import('../lib/agentApi')>()), agentApi }))

const { AgentStore } = await import('../desk/agent/agentStore.svelte')
const { default: AgentFlow } = await import('../desk/agent/AgentFlow.svelte')

/// An entry of a conversation, as the agent stores it.
let seq = 0
const said = (message: object) => ({ id: `e${++seq}`, type: 'message', seq, message }) as unknown as FlowDetail['entries'][number]
const asked = () => said({ role: 'user', content: [{ type: 'text', text: 'hi' }] })

Element.prototype.scrollTo ??= () => {}
Element.prototype.animate ??= () => ({ cancel() {}, playState: 'idle' }) as unknown as Animation

globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
}

const ll = get(LL)
const entry = { url: 'https://127.0.0.1:3770', token: 't', id: 's' } as never
/// Lets what was answered be acted on.
const settle = () => new Promise((resolve) => setTimeout(resolve, 0))

describe('replying to a task', () => {
  let store: InstanceType<typeof AgentStore>
  /// Answers the replies sent, in turn.
  let answers: ((f: Flow) => void)[]

  beforeEach(async () => {
    vi.clearAllMocks()
    answers = []
    agentApi.list.mockResolvedValue({ flows: [flow('a'), flow('b')], configured: true, maxRunning: 3, hostname: 'h' })
    agentApi.detail.mockImplementation(async (_e: unknown, id: string) => detailOf(id))
    agentApi.events.mockImplementation((_e: unknown, signal: AbortSignal, _on: unknown, onOpen?: () => void) => {
      onOpen?.()
      return new Promise<void>((resolve) => signal.addEventListener('abort', () => resolve()))
    })
    agentApi.reply.mockImplementation(() => new Promise((resolve) => answers.push(resolve)))
    agentApi.answer.mockResolvedValue(undefined)
    store = new AgentStore(entry)
    store.start()
    await store.refresh()
    await store.open('a')
  })

  const show = (props = {}) => render(AgentFlow, { store, now: new Date(), onback: vi.fn(), onopen: vi.fn(), ...props })
  const field = () => screen.getByRole('textbox') as HTMLTextAreaElement
  const press = (key: string, more = {}) => fireEvent.keyDown(window, { key, ...more })

  it('sends to the task it was written for when another is opened while its file arrives', async () => {
    let arrive = (_: { id: string }) => {}
    agentApi.upload.mockReturnValue(new Promise((resolve) => (arrive = resolve)))
    show()
    await fireEvent.input(field(), { target: { value: 'for a' } })
    store.draft('a').atts.addFiles([new File(['x'], 'x.log')] as never)
    await fireEvent.click(screen.getByRole('button', { name: ll.deskAgentSend() }))

    await store.open('b')
    await settle()
    await fireEvent.input(field(), { target: { value: 'for b' } })
    arrive({ id: 'file1' })
    await settle()
    expect(agentApi.reply).toHaveBeenCalledTimes(1)
    expect(agentApi.reply.mock.calls[0].slice(1, 4)).toEqual(['a', 'for a', ['file1']])

    answers[0](flow('a'))
    await settle()
    expect(store.draft('a').text).toBe('')
    expect(store.draft('b').text).toBe('for b')
  })

  it('keeps what is being written when the failed step is asked for again', async () => {
    const entries = [asked(), said({ role: 'assistant', content: [], stopReason: 'error', errorMessage: 'no such model' })]
    agentApi.detail.mockImplementation(async (_e: unknown, id: string) => ({ ...detailOf(id), flow: flow(id, 'failed'), entries }))
    await store.open('a')
    show()
    expect(await screen.findByText('no such model')).toBeInTheDocument()
    await fireEvent.input(field(), { target: { value: 'half a tho' } })
    await fireEvent.click(await screen.findByRole('button', { name: ll.deskAgentRetry() }))
    expect(agentApi.reply.mock.calls[0].slice(1, 4)).toEqual(['a', ll.deskAgentRetryPrompt(), []])
    answers[0](flow('a'))
    await settle()
    expect(store.draft('a').text).toBe('half a tho')
  })

  describe('a digit', () => {
    beforeEach(async () => {
      agentApi.detail.mockImplementation(async (_e: unknown, id: string) => ({
        ...detailOf(id),
        flow: { ...flow(id, 'waiting'), waiting: 'clarify' },
        entries: [asked(), said({ role: 'assistant', content: [{ type: 'toolCall', id: 't1', name: 'ask_user', arguments: { question: 'Which one?' } }] })],
        pending: { id: 'p1', toolCallId: 't1', kind: 'clarify', summary: 'Which one?', options: ['one', 'two'] },
      }))
      await store.open('a')
    })

    it('picks an option of the question asked', async () => {
      show()
      await settle()
      await press('2')
      expect(agentApi.answer.mock.calls.map((c) => c[2])).toEqual([{ id: 'p1', action: 'pick', index: 1 }])
    })

    it("is the browser's with a modifier, and nobody's under the lock screen", async () => {
      const onback = vi.fn()
      const { rerender } = show({ onback })
      await settle()
      await press('2', { ctrlKey: true })
      await press('2', { metaKey: true })
      await press('2', { altKey: true })
      await rerender({ locked: true, onback })
      await press('2')
      await press('Escape')
      expect(agentApi.answer).not.toHaveBeenCalled()
      expect(onback).not.toHaveBeenCalled()
    })
  })

  it('keeps in-flight send lock across remount and disables attachment removal while sending', async () => {
    agentApi.upload.mockResolvedValue({ id: 'file1' })
    const first = show()
    await fireEvent.input(field(), { target: { value: 'hello' } })
    store.draft('a').atts.addFiles([new File(['x'], 'x.log')] as never)
    await settle()
    await fireEvent.click(screen.getByRole('button', { name: ll.deskAgentSend() }))
    await settle()
    expect(screen.getByRole('button', { name: ll.deskAgentRemoveAttachment() })).toBeDisabled()

    first.unmount()
    show()
    expect(field()).toHaveAttribute('readonly')
    expect(screen.getByRole('button', { name: ll.deskAgentSend() })).toBeDisabled()

    answers[0](flow('a'))
    await settle()
    expect(field()).not.toHaveAttribute('readonly')
  })
})
