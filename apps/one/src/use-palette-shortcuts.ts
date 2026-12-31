import { useEffect, useLayoutEffect, useRef } from 'react'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { paletteShortcuts } from './palette-shortcuts'

export function usePaletteShortcuts(
  surface: 'CommandPalette' | 'SyncBranch',
  owner: unknown,
  selected: string | undefined,
  query: string,
) {
  const keys = useRef<ReturnType<typeof paletteShortcuts> | null>(null)
  useEffect(() => {
    const shortcuts = paletteShortcuts(surface, desktopShortcutProfile())
    keys.current = shortcuts
    window.addEventListener('blur', shortcuts.reset)
    return () => {
      window.removeEventListener('blur', shortcuts.reset)
      keys.current = null
    }
  }, [surface])
  // A confirmation chord must still refer to the same highlighted action.
  useLayoutEffect(() => keys.current?.reset(), [surface, owner, selected, query])
  return keys
}
