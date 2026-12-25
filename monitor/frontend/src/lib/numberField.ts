/// What a number field is bound to: the text a page set, a number once it was
/// typed into, `null` once it was emptied (Svelte's `bind:value`).
export type NumberField = string | number | null

/// [field]'s number, null when it is empty.
export function numberOf(field: NumberField): number | null {
  const text = String(field ?? '').trim()
  return text === '' ? null : Number(text)
}
