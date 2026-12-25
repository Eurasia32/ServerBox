/// A plugin's page asks its app again every few seconds, which runs a command
/// on the server: only while there is somebody to see it.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { render } from '@testing-library/svelte'
import ReactivePluginView from '../desk/webapps/ReactivePluginView.svelte'
import type { UiActionResult, UiSpec } from '../desk/webapps/uiNode'

const spec = {
  initialState: {},
  derived: {},
  sheets: {},
  pages: {},
  poll: { action: 'list', intervalMs: 5000 },
  root: { type: 'text', text: 'processes' },
} as unknown as UiSpec

describe('a plugin page', () => {
  beforeEach(() => void vi.useFakeTimers())
  afterEach(() => void vi.useRealTimers())

  it('polls while its window is shown, and at once when it is shown again', async () => {
    const onaction = vi.fn(async () => ({}) as UiActionResult)
    const { rerender } = render(ReactivePluginView, { props: { spec, onaction, visible: true } })
    await vi.advanceTimersByTimeAsync(10_500)
    expect(onaction).toHaveBeenCalledTimes(2)

    await rerender({ visible: false })
    await vi.advanceTimersByTimeAsync(60_000)
    expect(onaction).toHaveBeenCalledTimes(2)

    await rerender({ visible: true })
    await vi.advanceTimersByTimeAsync(100)
    expect(onaction).toHaveBeenCalledTimes(3)
    await vi.advanceTimersByTimeAsync(5_000)
    expect(onaction).toHaveBeenCalledTimes(4)
  })
})
