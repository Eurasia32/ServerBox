import { describe, expect, it } from 'vitest'
import { afterTypeChange, defaultThreshold } from '../desk/apps/settings/ruleDefaults'

describe('a rule whose type was changed', () => {
  const rule = { name: 'r', monitor_type: 'network', matcher: 'cpu0', threshold: '>=80%' }

  it('lets go of the reading of the old type, and takes a unit of the new one', () => {
    expect(afterTypeChange(rule)).toEqual({ name: 'r', monitor_type: 'network', matcher: '', threshold: defaultThreshold('network') })
    expect(afterTypeChange({ ...rule, monitor_type: 'temp', threshold: '>=10m/s' }).threshold).toBe('>=70c')
  })

  it('keeps a threshold that was typed in', () => {
    expect(afterTypeChange({ ...rule, monitor_type: 'memory', threshold: '>=93%' }).threshold).toBe('>=93%')
  })
})
