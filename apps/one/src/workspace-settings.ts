import type { WorkspacePreferences } from './workspace-picker'
import { desktopText, type DesktopLocale } from './desktop-language'

export const workspaceModes = ['last_used', 'local', 'new_worktree'] as const
type Mode = (typeof workspaceModes)[number]
export type WorkspaceEdit =
  | { defaultWorkspace: Mode }
  | { defaultBase: boolean }
  | { accent: boolean }
  | { syncDefault: boolean }
  | { syncBranches: string[] }

export function syncBranchNames(text: string) {
  return [
    ...new Set(
      text
        .split(/[, \t\n]/)
        .map((name) => name.trim())
        .filter(Boolean),
    ),
  ]
}

function key(owner: string, field: string) {
  return JSON.stringify(['goddard.one.workspace.v1', owner, field])
}

// Persist only the edited field. Other defaults continue to follow the desktop profile.
export function saveWorkspaceEdit(
  owner: string,
  edit: WorkspaceEdit,
  storage: Pick<Storage, 'setItem'>,
) {
  const [field, value] = Object.entries(edit)[0]!
  storage.setItem(key(owner, field), JSON.stringify(value))
}

export function readWorkspaceOverrides(owner: string, storage: Pick<Storage, 'getItem'>) {
  const result: Partial<WorkspacePreferences> = {}
  for (const field of ['defaultWorkspace', 'defaultBase', 'accent', 'syncDefault', 'syncBranches'] as const) {
    try {
      const value: unknown = JSON.parse(storage.getItem(key(owner, field)) ?? 'null')
      if (field === 'defaultWorkspace') {
        const mode = workspaceModes.find((mode) => mode === value)
        if (mode) result.defaultWorkspace = mode
      } else if (field === 'syncBranches') {
        if (Array.isArray(value) && value.every((item) => typeof item === 'string'))
          result.syncBranches = value
      } else if (typeof value === 'boolean') result[field] = value
    } catch {
      // A damaged preference should not hide the remaining settings.
    }
  }
  return result
}

export function workspaceSettings(locale: DesktopLocale, query: string) {
  const page = desktopText(locale, 'settings.general')
  const sessions = desktopText(locale, 'settings.group_sessions')
  const git = desktopText(locale, 'settings.group_git')
  const terms = query.toLowerCase().trim().split(/\s+/)
  function card(group: string, label: string, description: string, options: string[]) {
    const text = [page, group, label, description, ...options].join(' ').toLowerCase()
    return terms.every((term) => text.includes(term)) ? { label, description, options } : null
  }
  return {
    mode: card(
      sessions,
      desktopText(locale, 'settings.default_workspace'),
      desktopText(locale, 'settings.default_workspace_description'),
      [
        desktopText(locale, 'settings.default_workspace_last_used'),
        desktopText(locale, 'workspace.local'),
        desktopText(locale, 'workspace.new_worktree'),
      ],
    ),
    base: card(
      git,
      desktopText(locale, 'settings.new_worktree_base'),
      desktopText(locale, 'settings.new_worktree_base_description'),
      [
        desktopText(locale, 'settings.new_worktree_base_default'),
        desktopText(locale, 'settings.new_worktree_base_last_used'),
      ],
    ),
    sync: card(
      git,
      desktopText(locale, 'settings.new_worktree_sync_default_branch'),
      desktopText(locale, 'settings.new_worktree_sync_default_branch_description'),
      [desktopText(locale, 'settings.new_worktree_sync_branches')],
    ),
  }
}
