import { FileAttributeKey, FileManager, NSURL } from 'one/macos/Foundation'
import { desktopDirectory } from './legacy-terminal-state.macos'
import { historyNamespace, historyPath } from './terminal-history'
import { boundedText, scrollbackOutput } from './terminal-scrollback-snapshot'

export function terminalHistory(scope: string, id: string) {
  const root = desktopDirectory()
  if (!root) throw new Error('Terminal history directory unavailable.')
  const { directory, path } = historyPath(
    root,
    historyNamespace(globalThis.localStorage, scope),
    id,
  )
  const files = FileManager.default
  return {
    read() {
      const bytes = files.contents(path)
      return bytes ? scrollbackOutput(new Uint8Array(bytes)) : null
    },
    save(text: string) {
      files.createDirectoryAtPathWithIntermediateDirectoriesAttributes(
        directory,
        true,
        new Map([[FileAttributeKey.posixPermissions, 0o700]]),
      )
      const temp = directory + '/.' + crypto.randomUUID() + '.tmp'
      const data = new TextEncoder().encode(boundedText(text)).buffer as ArrayBuffer
      if (!files.createFile(temp, data, new Map([[FileAttributeKey.posixPermissions, 0o600]])))
        throw new Error('Could not write terminal history.')
      try {
        if (files.fileExistsAtPath(path))
          files.replaceItemAtURL(NSURL.initFileURLWithPath(path), NSURL.initFileURLWithPath(temp))
        else files.moveItemAtPathToPath(temp, path)
      } finally {
        if (files.fileExistsAtPath(temp)) files.removeItemAtPath(temp)
      }
    },
    remove() {
      if (files.fileExistsAtPath(path)) files.removeItemAtPath(path)
    },
  }
}
