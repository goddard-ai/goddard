import { FileManager } from 'one/macos/Foundation'
import { desktopDirectory } from './desktop-directory.macos'

export function initialMarkdownPreviewPreference() {
  const directory = desktopDirectory()
  if (!directory) return { key: null, enabled: false }
  const key = `goddard.one.file-markdown-preview:${directory}`
  try {
    const saved = localStorage.getItem(key)
    if (saved === 'true' || saved === 'false') return { key, enabled: saved === 'true' }
  } catch {
    // Read the legacy preference even when browser storage is unavailable.
  }
  try {
    const bytes = FileManager.default.contents(`${directory}/state.json`)
    if (bytes) {
      const value: unknown = JSON.parse(new TextDecoder().decode(bytes))
      return {
        key,
        enabled: !!value && typeof value === 'object' &&
          'markdown_preview' in value && value.markdown_preview === true,
      }
    }
  } catch {
    // An unreadable state file uses the default source view.
  }
  return { key, enabled: false }
}
