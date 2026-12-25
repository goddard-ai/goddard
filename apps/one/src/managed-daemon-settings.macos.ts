import { Bundle, FileManager, NSUUID, NSURL, ProcessInfo } from 'one/macos/Foundation'
import { ManagedDaemonHostError, type ManagedDaemonSettings } from './managed-daemon'

/** Read the desktop's daemon settings, initializing a fresh installation. */
export async function readMacDaemonSettings(): Promise<ManagedDaemonSettings> {
  const env = ProcessInfo.processInfo.environment
  const files = FileManager.default
  const resources = Bundle.main.resourcePath
  const profile = resources && files.contents(`${resources}/goddard-daemon-profile`)
  const override = env.GODDARD_DEV_DATA_DIR?.trim()
  if (profile && new TextDecoder().decode(profile).trim() === 'debug' && !override)
    throw new ManagedDaemonHostError('Set GODDARD_DEV_DATA_DIR to start the One preview with isolated data.')
  const home = NSURL.initString(files.homeDirectoryForCurrentUser)?.path
  const directory = override || (home ? `${home}/.goddard` : null)
  if (!directory) throw new ManagedDaemonHostError('The daemon settings directory is unavailable.')
  const primary = `${directory}/app.json`
  const legacy = `${directory}/settings.json`
  let path = files.fileExistsAtPath(primary)
    ? primary
    : files.fileExistsAtPath(legacy)
      ? legacy
      : null
  if (!path) {
    const token = NSUUID.init().uuidString.toLowerCase()
    const temporary = `${directory}/.app-${NSUUID.init().uuidString}.tmp`
    const data = new TextEncoder().encode(
      JSON.stringify({
        daemon_exposure: {
          enabled: false,
          port: 34123,
          allowed_origins: ['http://localhost:3001'],
          token,
        },
      }),
    ).buffer as ArrayBuffer
    try {
      files.createDirectoryAtPathWithIntermediateDirectoriesAttributes(directory, true)
      if (!files.createFile(temporary, data, new Map([['posixPermissions', 0o600]])))
        throw new Error('Could not create temporary settings.')
      // A hard link publishes the complete file without replacing a concurrent writer.
      if (!files.fileExistsAtPath(legacy)) {
        try {
          files.linkItemAtPathToPath(temporary, primary)
        } catch {
          if (!files.fileExistsAtPath(primary)) throw new Error('Could not publish settings.')
        }
      }
      path = files.fileExistsAtPath(primary) ? primary : legacy
    } catch {
      throw new ManagedDaemonHostError('The daemon settings could not be initialized.')
    } finally {
      if (files.fileExistsAtPath(temporary)) {
        try {
          files.removeItemAtPath(temporary)
        } catch {
          // A private temporary file may remain if cleanup fails.
        }
      }
    }
  }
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
    listenerPort: port,
    allowedOrigins: origins,
    exposure: value.enabled ? { port, allowedOrigins: origins, token: value.token } : null,
  }
}
