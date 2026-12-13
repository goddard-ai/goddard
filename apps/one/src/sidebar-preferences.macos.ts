import { FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'

/** Read the existing desktop's app-state ordering without modifying it. */
export function readMacSidebarPreferences(): {
  ordering: 'last_updated' | 'last_created'
  grouping: 'date' | 'project'
} {
  const defaults = { ordering: 'last_updated' as const, grouping: 'date' as const }
  const home = NSURL.initString(FileManager.default.homeDirectoryForCurrentUser)?.path
  const directory =
    ProcessInfo.processInfo.environment.GODDARD_DEV_DATA_DIR?.trim() ||
    (home ? `${home}/Library/Application Support/Goddard` : null)
  if (!directory) return defaults
  try {
    const bytes = FileManager.default.contents(`${directory}/state.json`)
    if (!bytes) return defaults
    const value: unknown = JSON.parse(new TextDecoder().decode(bytes))
    if (!value || typeof value !== 'object') return defaults
    const state = value as { sidebar_ordering?: unknown; sidebar_grouping?: unknown }
    return {
      ordering:
        state.sidebar_ordering === 'last_created' || state.sidebar_ordering === 'oldest'
          ? 'last_created'
          : 'last_updated',
      grouping: state.sidebar_grouping === 'project' ? 'project' : 'date',
    }
  } catch {
    return defaults
  }
}
