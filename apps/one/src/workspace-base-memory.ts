import type { AgentSession } from '@waku/client'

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
  return {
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
      if (!key || workspace?.kind !== 'newWorktree' || !workspace.baseBranch?.trim()) return
      try {
        ;(storage ?? localStorage).setItem(key, workspace.baseBranch)
      } catch {
        /* A preference failure must not roll back an accepted draft change. */
      }
    },
  }
}
