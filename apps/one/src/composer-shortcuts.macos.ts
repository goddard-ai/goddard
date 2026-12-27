import { FileHandle, FileManager, NSURL } from 'one/macos/Foundation'
import { composerShortcuts, keybindingsLimit } from './composer-shortcuts'

let cached:
  | { desktop: ReturnType<typeof composerShortcuts>; preview: ReturnType<typeof composerShortcuts> }
  | undefined

// Read the local desktop profile once, even when the selected task is remote.
export function desktopComposerShortcuts(context?: 'WireframePreview') {
  if (!cached) {
    let saved: ArrayBuffer | undefined
    try {
      const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
      const file = home && FileHandle.initForReadingAtPath(home + '/.goddard/keybindings.json')
      if (file) {
        try {
          saved = file.readData(keybindingsLimit + 1)
        } finally {
          file.close()
        }
      }
    } catch {
      // An absent or unreadable profile uses the catalog default.
    }
    cached = {
      desktop: composerShortcuts(saved),
      preview: composerShortcuts(saved, 'WireframePreview'),
    }
  }
  return context ? cached.preview : cached.desktop
}
