import { FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'
import { readRemoteHosts } from './remote-hosts'

/** Read the GPUI desktop's host records without changing its settings file. */
export function readMacRemoteHosts() {
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  const directory =
    ProcessInfo.processInfo.environment.GODDARD_DEV_DATA_DIR?.trim() ||
    (home ? `${home}/.goddard` : null)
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
