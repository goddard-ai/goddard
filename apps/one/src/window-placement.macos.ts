import { NSApplication, NSScreen } from 'one/macos/AppKit'
import { UserDefaults } from 'one/macos/Foundation'
import { legacyWindowPlacement, windowFrame } from './window-placement-core'

// One names the AppKit autosave frame after the main window identifier.
// Only seed an unsaved window. Subsequent launches belong to AppKit.
export async function seedWindowPlacement(
  state: unknown,
  current: () => { state: { mode: string }; setMode(mode: 'maximized'): Promise<unknown> } | null,
) {
  if (UserDefaults.standard.string('NSWindow Frame main')) return
  const window = await (await NSApplication.shared).mainWindow
  if (!window || (await window.frameAutosaveName) !== 'main' || (await window.inLiveResize)) return
  const saved = legacyWindowPlacement(state)
  if (current()?.state.mode !== 'normal' || UserDefaults.standard.string('NSWindow Frame main'))
    return
  if (saved) {
    // The pinned host lacks ColorSync's display UUID lookup. Re-anchor
    // GPUI's display-relative offsets on the primary screen.
    const screen = NSScreen.screens[0]?.frame
    if (screen) await window.setFrameDisplay(windowFrame(saved, screen), true)
  }
  if (!saved || saved.maximized) {
    const desktop = current()
    if (desktop?.state.mode === 'normal') await desktop.setMode('maximized')
  }
}
