import type { TranslationFunctions } from '../i18n/i18n-types'
import type { AppFault } from '../types'
import { ApiError } from './api'
import { errorText } from './errorText'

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

/// User-facing explanation for a Monitor app mutation refusal (`ApiError`).
export function appRefusalText(e: unknown, ll: TranslationFunctions): string {
  if (e instanceof ApiError) {
    const body = e.body as { error?: string; path?: string } | undefined
    if (body?.error === 'publisherKeyChanged') return ll.settingsAppKeyChanged()
    if (body?.error === 'revoked' || body?.error === 'appRevoked') return ll.settingsAppRevoked()
    const reason = [body?.error ?? e.message, body?.path].filter(Boolean).join(' ')
    return ll.settingsAppRefused({ reason })
  }
  return errorText(e)
}
