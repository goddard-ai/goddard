import { writePrivateFile } from './private-file.macos'
import { FileManager } from 'one/macos/Foundation'
import { desktopDirectory } from './desktop-directory.macos'
import { historyNamespace, historyPath } from './terminal-history-store'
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
      writePrivateFile(
        directory,
        path,
        new TextEncoder().encode(boundedText(text)).buffer as ArrayBuffer,
      )
    },
    remove() {
      if (files.fileExistsAtPath(path)) files.removeItemAtPath(path)
    },
  }
}
