import { proxy } from 'onyxia/valtio'
import { defaultFamilies } from './font-stack'

export type FontField = keyof typeof defaultFamilies
export const fontFamilies = proxy({ ...defaultFamilies })

function key(owner: string, field: FontField) {
  return JSON.stringify(['goddard.one.font-family.v1', owner, field])
}

export function restoreFamilies(
  owner: string,
  base: Record<FontField, string | null>,
  storage: Pick<Storage, 'getItem'>,
) {
  for (const field of Object.keys(defaultFamilies) as FontField[]) {
    let name = base[field]?.trim() || defaultFamilies[field]
    try {
      const stored = storage.getItem(key(owner, field))
      // An explicit reset must supersede a custom family imported from GPUI.
      if (stored !== null) name = stored.trim() || defaultFamilies[field]
    } catch {}
    fontFamilies[field] = name
  }
}

export function saveFamily(
  owner: string,
  field: FontField,
  value: string,
  storage: Pick<Storage, 'setItem'>,
) {
  const name = value.trim()
  if (!name) throw new Error('Missing font family')
  storage.setItem(key(owner, field), name === defaultFamilies[field] ? '' : name)
  fontFamilies[field] = name
}

export function installedFamilies(names: string[]) {
  return [
    ...new Set([...Object.values(defaultFamilies), ...names.map((n) => n.trim()).filter(Boolean)]),
  ].sort()
}

export function filterFamilies(names: string[], query: string) {
  const term = query.trim().toLowerCase()
  return term ? names.filter((name) => name.toLowerCase().includes(term)) : names
}

export function moveFontCursor(index: number | null, count: number, down: boolean) {
  if (!count) return null
  if (index === null) return down ? 0 : count - 1
  return (index + count + (down ? 1 : -1)) % count
}
