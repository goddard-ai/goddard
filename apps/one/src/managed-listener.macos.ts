import { FileManager } from 'one/macos/Foundation'
import { desktopDirectory } from './desktop-directory.macos'
import { createManagedListener } from './managed-listener'
import { writePrivateFile } from './private-file.macos'

function location() {
  const root = desktopDirectory()
  if (!root) throw new Error('The desktop settings directory is unavailable.')
  const directory = root + '/one'
  return { directory, path: directory + '/listener.json' }
}

// Keep One's listener preferences separate from the original app.json.
// Authentication continues to use the existing managed daemon credential.
export function createMacManagedListener() {
  return createManagedListener({
    read() {
      const { path } = location()
      const files = FileManager.default
      if (!files.fileExistsAtPath(path)) return null
      const bytes = files.contents(path)
      if (!bytes) throw new Error('Could not read listener settings.')
      return new TextDecoder().decode(bytes)
    },
    write(text) {
      const { directory, path } = location()
      writePrivateFile(directory, path, new TextEncoder().encode(text).buffer as ArrayBuffer)
    },
  })
}
