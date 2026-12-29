import { savedProjectOrder } from './sidebar-project-order'
import { desktopDirectory } from './desktop-directory.macos'
import { FileManager } from 'one/macos/Foundation'

/** Read the existing desktop's app-state ordering without modifying it. */
export function readMacSidebarPreferences(): {
  ordering: 'last_updated' | 'last_created'
  grouping: 'date' | 'project'
  projectOrder: string[]
  collapsedGroups: string[]
} {
  const defaults = {
    ordering: 'last_updated' as const,
    grouping: 'date' as const,
    projectOrder: [],
    collapsedGroups: ['dormant'],
  }
  const directory = desktopDirectory()
  if (!directory) return defaults
  try {
    const bytes = FileManager.default.contents(`${directory}/state.json`)
    if (!bytes) return defaults
    const value: unknown = JSON.parse(new TextDecoder().decode(bytes))
    if (!value || typeof value !== 'object') return defaults
    const state = value as {
      sidebar_project_ordering?: unknown
      sidebar_project_order?: unknown
      sidebar_ordering?: unknown
      sidebar_grouping?: unknown
      sidebar_collapsed_groups?: unknown
    }
    return {
      projectOrder: savedProjectOrder(state),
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
