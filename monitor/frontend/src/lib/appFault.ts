import type { TranslationFunctions } from '../i18n/i18n-types'
import type { AppFault } from '../types'

/// How an app that was stopped kept failing.
export function appFaultText(fault: AppFault, ll: TranslationFunctions): string {
  switch (fault) {
    case 'cpu':
      return ll.appFaultCpu()
    case 'timeout':
      return ll.appFaultTimeout()
    default:
      return ll.appFaultTrap()
  }
}
