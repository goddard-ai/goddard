import { FileHandle, FileManager } from 'one/macos/Foundation'
import { createActionJournal, installActionJournal } from './action-journal'
import { daemonSettingsDirectory, desktopDirectory } from './desktop-directory.macos'
import { writePrivateFile } from './private-file.macos'

const limit = 256 * 1024
function tail(path: string) {
  try {
    const file = FileHandle.initForReadingAtPath(path)
    if (!file) return ''
    try {
      const offset = Math.max(0, file.seekToEnd() - limit)
      file.seekToOffset(offset)
      const text = new TextDecoder().decode(file.readData(limit))
      return offset ? text.slice(text.indexOf('\n') + 1) : text
    } finally {
      file.close()
    }
  } catch {
    return ''
  }
}

let initialized = false
export function restoreActionJournal() {
  if (initialized) return
  initialized = true
  try {
    const root = desktopDirectory()
    const legacy = daemonSettingsDirectory()
    if (!root) return
    // The Rust desktop can be running concurrently. Only read its journal.
    const directory = root + '/One'
    const actions = directory + '/actions.jsonl'
    const seed = FileManager.default.fileExistsAtPath(actions)
      ? tail(actions)
      : legacy
        ? tail(legacy + '/actions.jsonl')
        : ''
    const batch = new Map<string, string>()
    function flush() {
      for (const [path, text] of batch) {
        try {
          const bytes = new TextEncoder().encode(path === actions ? journal.serialize() : text)
            .buffer as ArrayBuffer
          if (path === actions) {
            writePrivateFile(directory, path, bytes)
            continue
          }
          if (!FileManager.default.fileExistsAtPath(path)) {
            writePrivateFile(directory, path, bytes, 'create')
            continue
          }
          const file = FileHandle.initForWritingAtPath(path)
          if (!file) continue
          try {
            file.seekToEnd()
            file.write(bytes)
          } finally {
            file.close()
          }
        } catch {
          /* A read-only profile can still use in-memory suggestions. */
        }
      }
      batch.clear()
    }
    const journal = createActionJournal(seed, (file, row) => {
      if (!batch.size) setTimeout(flush, 0)
      const path = directory + '/' + file + '.jsonl'
      batch.set(path, (batch.get(path) ?? '') + JSON.stringify(row) + '\n')
    })
    installActionJournal(journal)
  } catch {
    /* Fall back to session-local history. */
  }
}
