import type { TranslationFunctions } from '../i18n/i18n-types'

/// Enough of a publisher key's fingerprint (`mldsa87:<hex>`) to compare with the
/// one its publisher shows.
export function publisherKeyText(key: string, ll: TranslationFunctions): string {
  return ll.settingsAppPublisherKey({ key: key.replace(/^mldsa87:/, '').slice(0, 16) })
}
