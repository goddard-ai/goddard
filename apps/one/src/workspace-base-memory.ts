import type { AgentSession, SessionWorkspace } from '@waku/client'

type Mode = 'local' | 'newWorktree'

export function legacyWorkspaceModes(state: unknown) {
  const saved = (state as { project_workspaces?: unknown } | null)?.project_workspaces
  const entries = new Map<string, Mode>()
  if (saved && typeof saved === 'object' && !Array.isArray(saved))
    for (const [id, workspace] of Object.entries(saved)) {
      const kind = (workspace as { kind?: unknown } | null)?.kind
      if (kind === 'local' || kind === 'newWorktree') entries.set(id, kind)
    }
  return entries
}

export function legacyWorkspaceBases(state: unknown) {
  const saved = (state as { project_worktree_bases?: unknown } | null)?.project_worktree_bases
  const entries = new Map<string, string>()
  if (saved && typeof saved === 'object' && !Array.isArray(saved))
    for (const [id, base] of Object.entries(saved))
      if (typeof base === 'string' && base.trim()) entries.set(id, base)
  return entries
}

// This is the last explicitly selected base for a planned checkout, distinct
// from the current workspace. Choosing Local never erases that selection.
export function workspaceBaseMemory(
  scope: string | null,
  task: Pick<AgentSession, 'project_id' | 'incognito'>,
  imported?: ReadonlyMap<string, string>,
  storage?: Pick<Storage, 'getItem' | 'setItem'>,
) {
  const key =
    scope && !task.incognito
      ? 'goddard.one.worktree-base.v1:' + JSON.stringify([scope, task.project_id])
      : null
  const modeKey = key && 'goddard.one.workspace-mode.v1:' + JSON.stringify([scope, task.project_id])
  return {
    initial(
      preferences: {
        defaultWorkspace?: 'local' | 'last_used' | 'new_worktree'
        defaultBase?: boolean
      },
      repository: boolean,
      modes?: ReadonlyMap<string, Mode>,
    ): SessionWorkspace {
      if (!repository || preferences.defaultWorkspace === 'local') return { kind: 'local' }
      let mode = modeKey ? modes?.get(task.project_id) : undefined
      if (modeKey && preferences.defaultWorkspace !== 'new_worktree') {
        try {
          const saved = (storage ?? localStorage).getItem(modeKey)
          if (saved === 'local' || saved === 'newWorktree') mode = saved
        } catch {
          // Keep the imported mode if storage is unavailable.
        }
      }
      if (preferences.defaultWorkspace !== 'new_worktree' && mode !== 'newWorktree')
        return { kind: 'local' }
      return { kind: 'newWorktree', baseBranch: preferences.defaultBase ? null : this.read() }
    },
    read() {
      if (!key) return null
      try {
        const saved = (storage ?? localStorage).getItem(key)
        if (saved?.trim()) return saved
      } catch {
        /* Desktop preferences are still available without browser storage. */
      }
      return imported?.get(task.project_id) ?? null
    },
    remember(workspace: AgentSession['workspace']) {
      if (!key || !modeKey || !workspace || workspace.kind === 'worktree') return
      try {
        const target = storage ?? localStorage
        target.setItem(modeKey, workspace.kind)
        if (workspace.kind === 'newWorktree' && workspace.baseBranch?.trim())
          target.setItem(key, workspace.baseBranch)
      } catch {
        /* A preference failure must not roll back an accepted draft change. */
      }
    },
  }
}
