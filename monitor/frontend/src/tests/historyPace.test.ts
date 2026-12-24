import { describe, expect, it } from 'vitest'
import { historyEvery } from '../lib/historyPace'

describe('historyEvery', () => {
  it('is the time a point stands for, from one minute to five', () => {
    expect(historyEvery(60)).toBe(60_000)
    expect(historyEvery(24 * 60)).toBe(288_000)
    expect(historyEvery(7 * 24 * 60)).toBe(300_000)
  })
})
