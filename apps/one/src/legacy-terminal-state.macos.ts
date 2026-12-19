import { FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'
import type { ResponsePayload } from '@waku/client'
import { importLegacyTerminals } from './legacy-terminal-layout'
import { readMacRemoteHosts } from './remote-hosts.macos'

export function readMacLegacyTerminals(catalog: Extract<ResponsePayload, { type: 'taskState' }>) {
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  const directory =
    ProcessInfo.processInfo.environment.GODDARD_DEV_DATA_DIR?.trim() ||
    (home ? `${home}/Library/Application Support/Goddard` : null)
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
