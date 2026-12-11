import { FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'
import { ManagedDaemonHostError, type ManagedDaemonSettings } from './managed-daemon'

/** Read the existing desktop's daemon settings without exposing its token. */
export async function readMacDaemonSettings(): Promise<ManagedDaemonSettings> {
  const env = ProcessInfo.processInfo.environment
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  const directory = env.GODDARD_DEV_DATA_DIR?.trim() || (home ? `${home}/.goddard` : null)
  if (!directory) throw new ManagedDaemonHostError('The daemon settings directory is unavailable.')
  const files = FileManager.default
  const primary = `${directory}/app.json`
  const legacy = `${directory}/settings.json`
  const path = files.fileExistsAtPath(primary)
    ? primary
    : files.fileExistsAtPath(legacy)
      ? legacy
      : null
  if (!path) throw new ManagedDaemonHostError('The existing daemon settings are unavailable.')
  const bytes = files.contents(path)
  if (!bytes) throw new ManagedDaemonHostError('The daemon settings could not be read.')
  let settings: unknown
  try {
    settings = JSON.parse(new TextDecoder().decode(bytes))
  } catch {
    throw new ManagedDaemonHostError('The daemon settings are invalid.')
  }
  if (!settings || typeof settings !== 'object' || !('daemon_exposure' in settings))
    throw new ManagedDaemonHostError('The daemon settings are incomplete.')
  const exposure = (settings as { daemon_exposure?: unknown }).daemon_exposure
  if (!exposure || typeof exposure !== 'object')
    throw new ManagedDaemonHostError('The daemon settings are incomplete.')
  const value = exposure as {
    token?: unknown
    enabled?: unknown
    port?: unknown
    allowed_origins?: unknown
  }
  if (typeof value.token !== 'string' || !value.token.trim())
    throw new ManagedDaemonHostError('The daemon authentication setting is missing.')
  const origins = value.allowed_origins ?? ['http://localhost:3001']
  if (!Array.isArray(origins) || origins.some((origin) => typeof origin !== 'string'))
    throw new ManagedDaemonHostError('The daemon origin settings are invalid.')
  if (value.enabled !== undefined && typeof value.enabled !== 'boolean')
    throw new ManagedDaemonHostError('The daemon exposure setting is invalid.')
  const port = value.port ?? 34123
  if (typeof port !== 'number' || !Number.isInteger(port) || port < 0 || port > 65535)
    throw new ManagedDaemonHostError('The daemon exposure port is invalid.')
  return {
    token: value.token,
    allowedOrigins: origins,
    exposure: value.enabled ? { port, allowedOrigins: origins, token: value.token } : null,
  }
}
