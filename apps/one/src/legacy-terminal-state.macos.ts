import { FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'
import type { ResponsePayload } from '@waku/client'
import { importLegacyTerminals } from './legacy-terminal-layout'
import { legacyScrollbackPath, scrollbackOutput } from './terminal-scrollback-snapshot'
import { readMacRemoteHosts } from './remote-hosts.macos'

export function desktopDirectory() {
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  return (
    ProcessInfo.processInfo.environment.GODDARD_DEV_DATA_DIR?.trim() ||
    (home ? `${home}/Library/Application Support/Goddard` : null)
  )
}
export function readMacLegacyScrollback(id: string) {
  const directory = desktopDirectory()
  const path = directory && legacyScrollbackPath(directory, id)
  if (!path) return ''
  const bytes = FileManager.default.contents(path)
  return bytes ? scrollbackOutput(new Uint8Array(bytes)) : ''
}

export function readMacLegacyTerminals(catalog: Extract<ResponsePayload, { type: 'taskState' }>) {
  const directory = desktopDirectory()
  if (!directory) return
  const path = `${directory}/state.json`
  const files = FileManager.default
  if (!files.fileExistsAtPath(path)) return
  const bytes = files.contents(path)
  if (!bytes) throw new Error('Could not read desktop state.')
  return importLegacyTerminals(
    JSON.parse(new TextDecoder().decode(bytes)),
    catalog,
    readMacRemoteHosts().length > 0,
  )
}
