import { FileManager } from 'one/macos/Foundation'
import { desktopDirectory } from './desktop-directory.macos'
import type { ResponsePayload } from '@waku/client'
import { importLegacyTerminals } from './legacy-terminal-layout'
import { legacyScrollbackPath, scrollbackOutput } from './terminal-scrollback-snapshot'
import { readMacRemoteHostSettings } from './remote-hosts.macos'

export function readMacLegacyScrollback(id: string) {
  const directory = desktopDirectory()
  const path = directory && legacyScrollbackPath(directory, id)
  if (!path) return ''
  const bytes = FileManager.default.contents(path)
  return bytes ? scrollbackOutput(new Uint8Array(bytes)) : ''
}

export function readMacDesktopState(): unknown {
  const directory = desktopDirectory()
  if (!directory) return
  const path = `${directory}/state.json`
  const files = FileManager.default
  if (!files.fileExistsAtPath(path)) return
  const bytes = files.contents(path)
  if (!bytes) throw new Error('Could not read desktop state.')
  return JSON.parse(new TextDecoder().decode(bytes))
}

export function readMacLegacyTerminals(
  catalog: Extract<ResponsePayload, { type: 'taskState' }>,
  state: unknown,
) {
  if (state === undefined) return
  return importLegacyTerminals(state, catalog, readMacRemoteHostSettings().length > 0)
}
