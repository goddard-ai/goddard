import { FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'

export function desktopDirectory() {
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  return (
    ProcessInfo.processInfo.environment.GODDARD_DEV_DATA_DIR?.trim() ||
    (home ? `${home}/Library/Application Support/Goddard` : null)
  )
}
