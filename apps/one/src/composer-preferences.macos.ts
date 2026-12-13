import { FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'

/** Read the existing desktop shortcut preference without changing its settings file. */
export function readMacComposerEnterSteers(): boolean {
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  const directory =
    ProcessInfo.processInfo.environment.GODDARD_DEV_DATA_DIR?.trim() ||
    (home ? `${home}/.goddard` : null)
  if (!directory) return false
  const files = FileManager.default
  const primary = `${directory}/app.json`
  const legacy = `${directory}/settings.json`
  const path = files.fileExistsAtPath(primary) ? primary : legacy
  try {
    if (!files.fileExistsAtPath(path)) return false
    const bytes = files.contents(path)
    if (!bytes) return false
    const settings: unknown = JSON.parse(new TextDecoder().decode(bytes))
    return (
      !!settings &&
      typeof settings === 'object' &&
      'composer_enter_steers' in settings &&
      settings.composer_enter_steers === true
    )
  } catch {
    return false
  }
}
