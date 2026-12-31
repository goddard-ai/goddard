import { createContext, useContext, useLayoutEffect, useRef, type RefObject } from 'react'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import {
  DesktopFavorites,
  favoriteKeys,
  dispatchFavorite,
  type ModelFavorite,
} from './model-favorites'

export type PickFavorite = (item: ModelFavorite | 'auto', fillDefault: boolean) => void
export const PickerFavoriteHost = createContext<RefObject<PickFavorite | null> | null>(null)

// Only the active composer picker can take a favorite chord from a dialog.
// Keep partial chords local to this opening, including when focus came from a terminal.
export function usePickerFavorite(active: boolean) {
  const host = useContext(PickerFavoriteHost)
  const { slots } = useContext(DesktopFavorites)
  const handler = useRef<((event: KeyboardEvent, dismiss: () => void) => boolean) | null>(null)
  useLayoutEffect(() => {
    if (!active || !host || !slots.length) return
    const keys = favoriteKeys(desktopShortcutProfile())
    handler.current = (event, dismiss) => {
      const choose = host.current
      if (!choose) return false
      return dispatchFavorite(keys, event, slots, (favorite) => choose(favorite, true), { dismiss })
    }
    return () => {
      handler.current = null
    }
  }, [active, host, slots])
  return handler
}
