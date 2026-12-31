import { NSApplication, NSScreen } from 'one/macos/AppKit'
import { FileHandle, Pipe, Process, UserDefaults } from 'one/macos/Foundation'
import { displayLookup, savedDisplay } from './display-lookup'
import { legacyWindowPlacement, windowFrame } from './window-placement-core'

function connectedDisplays() {
  return new Promise<string>((resolve) => {
    const child = Process.init()
    const pipe = Pipe.init()
    child.launchPath = '/usr/bin/osascript'
    child.arguments = ['-l', 'JavaScript', '-e', displayLookup]
    child.environment = { PATH: '/usr/bin:/bin' }
    child.standardInput = child.standardError = FileHandle.nullDevice
    child.standardOutput = pipe
    child.terminationHandler = (process) => {
      clearTimeout(timer)
      try {
        resolve(
          process.terminationStatus === 0
            ? new TextDecoder().decode(pipe.fileHandleForReading.availableData)
            : '',
        )
      } catch {
        resolve('')
      }
    }
    const timer = setTimeout(() => {
      resolve('')
      if (child.isRunning) child.terminate()
    }, 1000)
    try {
      child.run()
      pipe.fileHandleForWriting.close()
    } catch {
      clearTimeout(timer)
      resolve('')
    }
  })
}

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
  const displays = saved?.display && NSScreen.screens.length > 1 ? await connectedDisplays() : ''
  if (displays && (await window.inLiveResize)) return
  if (current()?.state.mode !== 'normal' || UserDefaults.standard.string('NSWindow Frame main'))
    return
  if (saved) {
    const screens = NSScreen.screens.map((item) => item.frame)
    const screen =
      (saved.display && displays && savedDisplay(saved.display, displays, screens)) || screens[0]
    if (screen) await window.setFrameDisplay(windowFrame(saved, screen), true)
  }
  if (!saved || saved.maximized) {
    const desktop = current()
    if (desktop?.state.mode === 'normal') await desktop.setMode('maximized')
  }
}
