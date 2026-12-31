import { get } from 'svelte/store'
import { LL } from '../i18n/i18n-svelte'

/// An installed app that did not let something be done (`sbm:app/guards`).
type Objection = {
  id: string
  title: string
  /// Empty when it gave none; null when it did not answer.
  reason: string | null
}

/// Who refused and why, a line for each, from the body of a `guarded` answer.
/// Returns an empty string when `objections` is absent, malformed, or empty.
export function guardedText(body: Record<string, unknown>): string {
  const ll = get(LL)
  if (!Array.isArray(body.objections)) return ''
  const lines: string[] = []
  for (const item of body.objections) {
    if (!item || typeof item !== 'object') continue
    const { title: app, reason } = item as Partial<Objection>
    if (typeof app !== 'string' || !app) continue
    if (reason === null) {
      lines.push(ll.appGuardSilent({ app }))
    } else if (typeof reason === 'string' && reason.length > 0) {
      lines.push(ll.appGuardRefusedWhy({ app, reason }))
    } else {
      lines.push(ll.appGuardRefused({ app }))
    }
  }
  return lines.join('\n')
}
