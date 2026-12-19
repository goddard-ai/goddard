import type { AgentSession, WakuClient } from '@waku/client'
import type { GitFileTarget } from './git-file-content'
import type { RemoteWorkspace } from './remote-workspace'

/** The finder follows the selected task's actual workspace or its planned base. */
export function remoteFileScope(
  task: Pick<AgentSession, 'project_id' | 'workspace' | 'incognito' | 'archived_at'>,
  projects: readonly { id: string; path: string }[],
) {
  const project = projects.find((item) => item.id === task.project_id)
  if (!project?.path || task.archived_at != null) return null
  const workspace = task.workspace
  if (workspace?.kind === 'worktree' && workspace.adoptedBy) return null
  const cwd = workspace?.kind === 'worktree' ? workspace.path : project.path
  if (!cwd) return null
  const baseRef = workspace?.kind === 'newWorktree' ? (workspace.baseBranch ?? null) : undefined
  return {
    cwd,
    baseRef,
    key: JSON.stringify([
      task.project_id,
      project.path,
      workspace?.kind ?? 'local',
      cwd,
      baseRef === undefined
        ? ['working', workspace?.kind === 'worktree' ? (workspace.baseBranch ?? null) : null]
        : ['base', baseRef],
      !!task.incognito,
    ]),
  }
}

export type RemoteFileRequest = {
  id: string
  hostId: string
  sessionId: string
  identity: object
  client: WakuClient
  cwd: string
  scope: string
  planned: boolean
  privateTask: boolean
  target: GitFileTarget
  current: () => boolean
}

const owners = new WeakMap<object, string>()
let nextOwner = 0
/** A replaced host configuration must not reuse a previous editor cache. */
export function remoteFinderEditorOwner(identity: object) {
  let owner = owners.get(identity)
  if (!owner) {
    owner = `remote-finder:${++nextOwner}`
    owners.set(identity, owner)
  }
  return owner
}

/** Fence asynchronous finder and preview actions to the original remote visit. */
export function remoteFinderCurrent(
  workspace: RemoteWorkspace,
  hostId: string,
  sessionId: string,
  identity: object,
  client: WakuClient,
  scope: string,
  visit: () => boolean,
) {
  if (
    !visit() ||
    !client.connected ||
    workspace.remotes.identityFor(hostId) !== identity ||
    workspace.remotes.clientFor(hostId) !== client
  )
    return false
  const host = workspace.remotes.state.hosts[hostId]
  const catalog = host?.catalog
  if (host?.phase !== 'connected' || !catalog || !('type' in catalog)) return false
  const task = catalog.sessions.find((item) => item.id === sessionId)
  return !!task && remoteFileScope(task, catalog.projects)?.key === scope
}
