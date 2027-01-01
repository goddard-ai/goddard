import { remoteMessageOwner } from './remote-draft-owner'
import { originalDraftHosts } from './legacy-saved-drafts'
import { writePrivateFile } from './private-file.macos'
import {
  changeHost,
  decodeHostChanges,
  encodeHostChanges,
  mergeHosts,
  sshAliases,
} from './remote-host-editor'
import type { RemoteHost } from './remote-host-records'
import { daemonSettingsDirectory, desktopDirectory } from './desktop-directory.macos'
import { forgetRemoteCatalog, remoteCatalogCache } from './remote-catalog-cache'
import { FileManager, NSURL } from 'one/macos/Foundation'
import { readRemoteHosts } from './remote-host-records'

/** Read the GPUI desktop's host records without changing its settings file. */
function legacyHosts() {
  const directory = daemonSettingsDirectory()
  if (!directory) throw new Error('The desktop settings directory is unavailable.')
  const files = FileManager.default
  const primary = `${directory}/app.json`
  const legacy = `${directory}/settings.json`
  const path = files.fileExistsAtPath(primary)
    ? primary
    : files.fileExistsAtPath(legacy)
      ? legacy
      : null
  if (!path) return []
  const data = files.contents(path)
  if (!data) throw new Error('Could not read remote host settings.')
  try {
    return readRemoteHosts(JSON.parse(new TextDecoder().decode(data)))
  } catch {
    throw new Error('Remote host settings are invalid.')
  }
}

function settings() {
  const root = desktopDirectory()
  if (!root) throw new Error('The desktop settings directory is unavailable.')
  const directory = root + '/one'
  const path = directory + '/remote-hosts.json'
  const files = FileManager.default
  const base = legacyHosts()
  let raw = null
  if (files.fileExistsAtPath(path)) {
    const bytes = files.contents(path)
    if (!bytes) throw new Error('Could not read One remote hosts.')
    raw = new TextDecoder().decode(bytes)
  }
  const changes = decodeHostChanges(raw)
  return { base, changes, directory, path, root }
}
export function readMacRemoteHostSettings() {
  const { base, changes } = settings()
  return mergeHosts(base, changes)
}
export function readMacSshAliases() {
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  const bytes = home && FileManager.default.contents(home + '/.ssh/config')
  return bytes ? sshAliases(new TextDecoder().decode(bytes)) : []
}
export async function updateMacRemoteHost(id: string, host: RemoteHost | null) {
  const { base, changes, directory, path, root } = settings()
  const previous = mergeHosts(base, changes).find((item) => item.id === id)
  const next = changeHost(base, changes, id, host)
  const records = await withCaches(
    mergeHosts(base, next),
    new Set(next.saved.map((item) => item.id)),
    false,
  )
  const latest = settings()
  if (
    latest.root !== root ||
    JSON.stringify([latest.base, latest.changes]) !== JSON.stringify([base, changes])
  )
    throw new Error('Remote host settings changed while saving.')
  if (
    previous &&
    (!host || JSON.stringify(previous.transport) !== JSON.stringify(host.transport))
  ) {
    forgetRemoteCatalog(globalThis.localStorage, root, id)
  }
  writePrivateFile(
    directory,
    path,
    new TextEncoder().encode(encodeHostChanges(next)).buffer as ArrayBuffer,
  )
  return records
}
export function readMacRemoteHosts() {
  const { base, changes } = settings()
  return withCaches(mergeHosts(base, changes), new Set(changes.saved.map((item) => item.id)))
}
function readLegacyCatalogs(root: string): unknown {
  const path = root + '/remote-catalogs.json'
  if (!FileManager.default.fileExistsAtPath(path)) return null
  const data = FileManager.default.contents(path)
  if (!data) throw new Error('Could not read desktop remote catalogs.')
  const parsed: unknown = JSON.parse(new TextDecoder().decode(data))
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed))
    throw new Error('Invalid desktop remote catalogs.')
  return parsed
}

// Only original GPUI endpoints can inherit a cached host's saved payloads.
export async function readMacDraftHosts() {
  const { base, changes, root } = settings()
  const trusted = originalDraftHosts(base, mergeHosts(base, changes))
  const owners = new Map<string, string>()
  await Promise.all(
    base
      .filter((host) => trusted.has(host.id))
      .map(async (host) => {
        owners.set(host.id, await remoteMessageOwner(root, host))
      }),
  )
  return { trusted, owners, catalogs: readLegacyCatalogs(root) }
}

async function withCaches(hosts: RemoteHost[], overridden: Set<string>, seed = true) {
  if (!hosts.length) return []
  const root = desktopDirectory()
  if (!root) throw new Error('The remote draft directory is unavailable.')
  let legacy: unknown
  const readLegacy = () => {
    if (legacy === undefined) {
      legacy = null
      legacy = readLegacyCatalogs(root)
    }
    return legacy
  }
  const records = await Promise.all(
    hosts.map(async (host) => {
      const draftOwner = await remoteMessageOwner(root, host)
      const cache = remoteCatalogCache(
        host,
        root,
        globalThis.localStorage,
        overridden.has(host.id) ? () => null : readLegacy,
        draftOwner,
      )
      let initial = null
      try {
        if (seed) initial = cache.load()
      } catch {}
      return { ...host, draftOwner, cache: { load: () => initial, save: cache.save } }
    }),
  )
  // Drop the full desktop snapshot, which can include detailed task records.
  legacy = null
  return records
}
