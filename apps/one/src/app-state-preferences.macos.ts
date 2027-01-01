import { legacyUnseenCompletions } from './unseen-replies'
import { savedProjectOrder } from './sidebar-project-order'
import { defaultHistory, type SidebarHistory } from './sidebar-history'
import { desktopDirectory } from './desktop-directory.macos'
import { FileManager } from 'one/macos/Foundation'

/** Read the existing desktop's sidebar and Markdown state without modifying it. */
export function readMacAppStatePreferences(): SidebarHistory & {
  unread?: ReadonlySet<string>
  archivedEmployees: string[]
  collapsedGroups: string[]
  directory: string | null
  markdown: boolean
} {
  const directory = desktopDirectory()
  const defaults = { ...defaultHistory, archivedEmployees: [], directory, markdown: false, collapsedGroups: ['dormant'] }
  if (!directory) return defaults
  try {
    const bytes = FileManager.default.contents(`${directory}/state.json`)
    if (!bytes) return defaults
    const value: unknown = JSON.parse(new TextDecoder().decode(bytes))
    if (!value || typeof value !== 'object') return defaults
    const state = value as {
      markdown_preview?: unknown
      sidebar_project_ordering?: unknown
      sidebar_project_order?: unknown
      sidebar_ordering?: unknown
      sidebar_grouping?: unknown
      sidebar_archived_employees?: unknown
      sidebar_collapsed_groups?: unknown
    }
    return {
      ...savedProjectOrder(state),
      unread: legacyUnseenCompletions(value),
      directory,
      markdown: state.markdown_preview === true,
      ordering:
        state.sidebar_ordering === 'last_created' || state.sidebar_ordering === 'oldest'
          ? 'last_created'
          : 'last_updated',
      grouping: state.sidebar_grouping === 'project' ? 'project' : 'date',
      archivedEmployees: Array.isArray(state.sidebar_archived_employees)
        ? state.sidebar_archived_employees.filter((id): id is string => typeof id === 'string') : [],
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
