import { FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'

/** Read the existing desktop's app-state ordering without modifying it. */
export function readMacSidebarOrdering(): 'last_updated' | 'last_created' {
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  const directory =
    ProcessInfo.processInfo.environment.GODDARD_DEV_DATA_DIR?.trim() ||
    (home ? `${home}/Library/Application Support/Goddard` : null)
  if (!directory) return 'last_updated'
  try {
    const bytes = FileManager.default.contents(`${directory}/state.json`)
    if (!bytes) return 'last_updated'
    const value: unknown = JSON.parse(new TextDecoder().decode(bytes))
    if (!value || typeof value !== 'object' || !('sidebar_ordering' in value)) return 'last_updated'
    return value.sidebar_ordering === 'last_created' || value.sidebar_ordering === 'oldest'
      ? 'last_created'
      : 'last_updated'
  } catch {
    return 'last_updated'
  }
}
