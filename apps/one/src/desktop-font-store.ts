import { proxy } from 'onyxia/valtio'
import {
  adjustFonts,
  defaultFonts,
  editFontSize,
  storedFonts,
  type FontAction,
  type FontSizes,
} from './desktop-font'

const storageKey = 'goddard.one.font-sizes.v1'
export const desktopFonts = proxy({ ...defaultFonts })

export function setDesktopFontSize(
  field: keyof FontSizes,
  size: number,
  storage: Pick<Storage, 'setItem'> = localStorage,
) {
  const next = editFontSize(desktopFonts, field, size)
  storage.setItem(storageKey, JSON.stringify(next))
  Object.assign(desktopFonts, next)
}

export function applyFontAction(action: FontAction) {
  const next = adjustFonts(desktopFonts, action)
  Object.assign(desktopFonts, next)
  try {
    localStorage.setItem(storageKey, JSON.stringify(next))
  } catch {
    // Keep shortcuts usable in windows without persistent storage.
  }
}

export function restoreDesktopFonts(base: FontSizes) {
  let raw = null
  try {
    raw = localStorage.getItem(storageKey)
  } catch {}
  Object.assign(desktopFonts, storedFonts(raw, base))
}
