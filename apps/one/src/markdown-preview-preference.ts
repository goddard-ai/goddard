import { proxy } from 'onyxia/valtio'

export const markdownPreview = proxy({ enabled: false, unsaved: false })
let storageKey: string | undefined

export function restoreMarkdownPreview(
  owner: string,
  directory: string | null,
  imported: boolean,
  storage: Pick<Storage, 'getItem'>,
) {
  // Keep the original file viewer key, including explicit Source over a GPUI Preview preference.
  storageKey = directory
    ? `goddard.one.file-markdown-preview:${directory}`
    : JSON.stringify(['goddard.one.file-markdown-preview', owner])
  let enabled = imported
  try {
    const value = storage.getItem(storageKey)
    if (value === 'true' || value === 'false') enabled = value === 'true'
  } catch {}
  Object.assign(markdownPreview, { enabled, unsaved: false })
}

export function setMarkdownPreview(enabled: boolean, storage: Pick<Storage, 'setItem'>) {
  // Editing source must stay possible even when the preference can't be saved.
  markdownPreview.enabled = enabled
  try {
    if (!storageKey) throw new Error('Missing preference owner')
    storage.setItem(storageKey, String(enabled))
    markdownPreview.unsaved = false
  } catch {
    markdownPreview.unsaved = true
  }
}

export function showMarkdownPreview(
  enabled: boolean,
  path: string,
  position?: string,
  previewPosition?: string,
) {
  // A link to a line or heading takes precedence until its viewer explicitly requests preview.
  return enabled && isMarkdownFile(path) && (!position || position === previewPosition)
}

export function isMarkdownFile(path: string) {
  return /\.(?:md|markdown|mdx|mdown)$/i.test(path)
}
