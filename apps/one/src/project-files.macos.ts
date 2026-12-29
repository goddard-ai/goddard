import { FileManager, NSURL } from 'one/macos/Foundation'
import type { ProjectFiles } from './project-location'

export const macProjectFiles: ProjectFiles = {
  directory(path) {
    const info = FileManager.default.fileExistsAtPathIsDirectory(path)
    return info.$ret && !!info.$out.isDirectory
  },
  bookmark(path) {
    try {
      const url = NSURL.initFileURLWithPathIsDirectory(path, true)
      const data = url.bookmarkDataOptionsIncludingResourceValuesForKeysRelativeTo([])
      if (data.byteLength) return Array.from(new Uint8Array(data))
    } catch {
      // Some volumes cannot supply Finder bookmarks.
    }
  },
  resolve(bookmark) {
    try {
      const url = NSURL.initResolvingBookmarkDataOptionsRelativeToBookmarkDataIsStale(
        Uint8Array.from(bookmark).buffer,
        ['withoutUI', 'withoutMounting'],
        null,
      ).$ret
      if (url.isFileURL && url.path) return url.path
    } catch {
      // An unavailable volume requires explicit folder selection.
    }
  },
}
