import type { MonitoringRule } from '../../../types'

/// What a new rule of a type compares with: a threshold in a unit its metric
/// is measured in, which the agent refuses to do without.
export function defaultThreshold(type: string): string {
  switch (type.trim()) {
    case 'network':
    case 'net':
      return '>=10m/s'
    case 'temperature':
    case 'temp':
      return '>=70c'
    default:
      return '>=80%'
  }
}

const DEFAULTS = ['cpu', 'network', 'temperature'].map(defaultThreshold)

/// [rule] once its type was changed: without the reading it picked of the old
/// one, and with a threshold of the right unit unless one was typed in.
export function afterTypeChange(rule: MonitoringRule): MonitoringRule {
  return {
    ...rule,
    matcher: '',
    threshold: DEFAULTS.includes(rule.threshold.trim()) ? defaultThreshold(rule.monitor_type) : rule.threshold,
  }
}
