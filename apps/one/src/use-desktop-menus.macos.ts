import { useEffect } from 'react'
import { NSApplication } from 'one/macos/AppKit'
import type { DesktopLocale } from './desktop-language'
import { applyDesktopMenus } from './desktop-menu-labels'
import { desktopMenuShortcuts } from './desktop-menu-shortcuts'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'

let shortcuts: ReturnType<typeof desktopMenuShortcuts> | undefined

export function useDesktopMenus(locale: DesktopLocale, focused: boolean) {
  useEffect(() => {
    shortcuts ??= desktopMenuShortcuts(desktopShortcutProfile())
    let active = true
    let timer: ReturnType<typeof setTimeout> | undefined
    // The host installs the menu bar after the first frame, then rebuilds
    // it after publishing the focused window. Never poll while idle.
    async function update(attempt: number) {
      const menu = await (await NSApplication.shared).mainMenu
      if (!active || (menu && applyDesktopMenus(menu, locale, shortcuts))) return
      if (attempt < 6) schedule(attempt + 1)
    }
    function schedule(attempt: number) {
      timer = setTimeout(
        () => void update(attempt).catch(() => {}),
        attempt ? 25 * 2 ** attempt : 0,
      )
    }
    schedule(0)
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [locale, focused])
}
