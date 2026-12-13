import { FileManager, NSURL, ProcessInfo } from 'one/macos/Foundation'

/** Read the existing desktop's app-state ordering without modifying it. */
export function readMacSidebarPreferences(): {
  ordering: 'last_updated' | 'last_created'
  grouping: 'date' | 'project'
  collapsedGroups: string[]
} {
  const defaults = {
    ordering: 'last_updated' as const,
    grouping: 'date' as const,
    collapsedGroups: ['dormant'],
  }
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
    const state = value as {
      sidebar_ordering?: unknown
      sidebar_grouping?: unknown
      sidebar_collapsed_groups?: unknown
    }
    return {
      ordering:
        state.sidebar_ordering === 'last_created' || state.sidebar_ordering === 'oldest'
          ? 'last_created'
          : 'last_updated',
      grouping: state.sidebar_grouping === 'project' ? 'project' : 'date',
      collapsedGroups: Array.isArray(state.sidebar_collapsed_groups)
        ? state.sidebar_collapsed_groups.flatMap((group: unknown) => {
            if (typeof group === 'string') return [group]
            if (group && typeof group === 'object') {
              if ('date' in group && typeof group.date === 'number') return [`date:${group.date}`]
              if ('project' in group && typeof group.project === 'string')
                return [`project:${group.project}`]
            }
            return []
          })
        : defaults.collapsedGroups,
    }
  } catch {
    return defaults
  }
}
