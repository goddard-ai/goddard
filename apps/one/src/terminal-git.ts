import type { AgentSession, WakuClient } from '@waku/client'
import { inspectGitRoot } from './git-file-content'
import { gitPanelFor, pendingGitOperation } from './git-operation'

export type TerminalGitRoot = {
  client: WakuClient
  scope: string
  root: string | null
  current: () => boolean
  verifyRoot: () => Promise<boolean>
}

// Resolve on the terminal's daemon, including for SSH. A reconnect can
// replace the worktree behind an unchanged pane and shell directory.
export function watchTerminalGitRoot(
  client: WakuClient,
  scope: string,
  directory: string,
  publish: (value: TerminalGitRoot | null) => void,
) {
  let generation = 0
  function resolved(root: string | null, visit: number) {
    const current = () => visit === generation && client.connected
    if (!current()) return
    // The directory can become a nested repository without a shell cd.
    // Update future commands, but never retarget an already open dialog.
    async function verifyRoot() {
      if (!current()) return false
      const latest = await inspectGitRoot(client, directory)
      if (!current()) return false
      if (latest === root) return root !== null
      resolved(latest, ++generation)
      return false
    }
    publish({ client, scope, root, current, verifyRoot })
  }
  const stop = client.subscribeConnectionState((state) => {
    const visit = ++generation
    publish(null)
    if (state !== 'connected') return
    void inspectGitRoot(client, directory)
      .then((root) => resolved(root, visit))
      .catch(() => {
        // A failed lookup cannot authorize operations against another task.
      })
  })
  return () => {
    generation++
    stop()
  }
}

// Task panels key Git operations by host and project, including linked
// worktrees outside the project directory. Never guess from a path prefix.
export function remoteTerminalGitDaemon(
  hostId: string,
  root: string,
  catalog: {
    projects: readonly { id: string; path: string }[]
    sessions: readonly Pick<AgentSession, 'project_id' | 'workspace'>[]
  },
) {
  const projects = new Set(catalog.projects.filter((p) => p.path === root).map((p) => p.id))
  for (const task of catalog.sessions) {
    const tree = task.workspace
    if (tree?.kind === 'worktree' && !tree.adoptedBy && tree.path === root)
      projects.add(task.project_id)
  }
  if (!projects.size) return undefined
  const [id] = projects
  if (projects.size !== 1 || !catalog.projects.some((p) => p.id === id && p.path)) return null
  return JSON.stringify(['remote', hostId, id])
}

function pendingReceipt(storage: Pick<Storage, 'getItem'>, key: string) {
  return (
    storage.getItem('goddard.one.pending-commit:' + key) !== null ||
    storage.getItem('goddard.one.pending-sync:' + key) !== null ||
    storage.getItem('goddard.one.legacy-landing:' + key) !== null
  )
}

// Older standalone SSH operations have a transport-specific journal.
// Do not silently move a receipt or allow it to bypass a busy task panel.
export function terminalGitTarget(
  storage: Pick<Storage, 'getItem'>,
  standalone: string,
  directory: string,
  root: string,
  project?: string,
) {
  const cwd = terminalGitDirectory(storage, standalone, directory, root)
  if (!cwd) return null
  if (!project) return { daemon: standalone, cwd }
  const old = JSON.stringify([standalone, cwd])
  const checkout = JSON.stringify([project, root])
  if (pendingGitOperation(old) || pendingGitOperation(checkout)) return null
  if (pendingReceipt(storage, old)) {
    if (gitPanelFor(checkout) || pendingReceipt(storage, checkout)) return null
    return { daemon: standalone, cwd }
  }
  return { daemon: project, cwd: root }
}

// Older terminal commands journaled the shell directory. Finish recovery
// there before starting new work at the shared repository root.
export function terminalGitDirectory(
  storage: Pick<Storage, 'getItem'>,
  daemon: string,
  directory: string,
  root: string,
) {
  if (directory === root) return root
  const nested = JSON.stringify([daemon, directory])
  const checkout = JSON.stringify([daemon, root])
  if (pendingGitOperation(nested)) return null
  if (!pendingReceipt(storage, nested)) return root
  if (pendingGitOperation(checkout) || gitPanelFor(checkout) || pendingReceipt(storage, checkout))
    return null
  return directory
}
