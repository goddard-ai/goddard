import type { AgentSession } from '@waku/client'
import { proxy } from 'onyxia/valtio'

export function projectOpenPath(
  local: boolean,
  task: Pick<AgentSession, 'workspace' | 'boss_managed' | 'planning' | 'friend_peer_id'> | null | undefined,
  projectPath?: string,
) {
  if (!local || task?.friend_peer_id) return null
  const workspace = task?.workspace
  if (workspace?.kind === 'worktree') return workspace.adoptedBy ? null : workspace.path
  if (task?.boss_managed && !task.planning) return null
  return projectPath || null
}

export function preferredWorkspaceApp<T extends { id: string }>(apps: T[], id: string | null) {
  return apps.find(app => app.id === id) ?? apps.find(app => app.id === 'finder') ?? apps[0]
}

// Import the desktop choice lazily. Preview choices belong to One's own
// profile, so rolling back never needs to rewrite the Rust settings file.
export function createOpenPreference(
  scope: () => string,
  storage: () => Pick<Storage, 'getItem' | 'setItem'>,
  legacy: () => string | null,
) {
  const state = proxy({ id: undefined as string | null | undefined })
  const key = () => 'goddard.one.open-in.v1:' + encodeURIComponent(scope())
  function load() {
    if (state.id !== undefined) return state.id
    let saved: string | null = null
    try { saved = storage().getItem(key()) } catch {}
    state.id = saved || legacy()
    return state.id
  }
  function choose(id: string) {
    state.id = id
    try { storage().setItem(key(), id) } catch {}
  }
  return { state, load, choose }
}
