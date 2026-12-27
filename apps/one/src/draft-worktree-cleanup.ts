import type { AgentSession, SessionWorkspace, WakuClient } from '@waku/client'
import { insideWorkspace, type CleanupGuard } from './archive-cleanup'
import { checkoutNeedsRecovery, rewindRecordKey } from './checkout-recovery'
import { fileEditors } from './git-file-editors'
import { beginGitOperation, gitPanelFor, watchGitCheckout } from './git-operation'
import { workspaceInUse } from './workspace-use'

type Checkout = Extract<SessionWorkspace, { kind: 'worktree' }>
type Guard = Pick<CleanupGuard, 'current' | 'held' | 'git' | 'projectPath'> & {
  drafts: () => Iterable<AgentSession>
}

// Only an explicit, eager Create action can give this client ownership.
// A path restored from storage, copied from Local or borrowed from another
// draft is not evidence that this instance created a disposable checkout.
const created = new WeakMap<
  Checkout,
  {
    client: WakuClient
    taskId: string
    projectId: string
    projectPath: string
    path: string
    head: Promise<string | undefined>
  }
>()

async function detachedHead(client: WakuClient, cwd: string, path: string, clean: boolean) {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'listWorktrees', cwd, skip_status: !clean },
  })
  if (response.type !== 'workspace' || response.result.type !== 'repoWorktrees') return
  const row = response.result.entries?.find(
    (item) => item.path.replace(/\/+$/, '') === path.replace(/\/+$/, ''),
  )
  if (row?.isMain !== false || row.branch || (clean && row.dirtyFiles !== 0)) return
  return row.head
}

export function trackDraftCheckout(
  client: WakuClient,
  task: AgentSession,
  projectPath: string,
  checkout: Checkout,
) {
  const head = detachedHead(client, projectPath, checkout.path, false).catch(() => undefined)
  created.set(checkout, {
    client,
    taskId: task.id,
    projectId: task.project_id,
    projectPath,
    path: checkout.path,
    head,
  })
  return head
}

function references(task: AgentSession, path: string) {
  return task.workspace?.kind === 'worktree' && insideWorkspace(task.workspace.path, path)
}

// Best effort and deliberately one-shot. A rejected or unacknowledged
// removal must never be retried against a later checkout with the same name.
export async function cleanupDraftCheckout(client: WakuClient, task: AgentSession, guard: Guard) {
  const checkout = task.workspace
  if (checkout?.kind !== 'worktree' || checkout.borrowed || checkout.adoptedBy) return false
  const receipt = created.get(checkout)
  if (
    !receipt ||
    receipt.client !== client ||
    receipt.taskId !== task.id ||
    receipt.projectId !== task.project_id ||
    receipt.projectPath !== guard.projectPath ||
    receipt.path !== checkout.path
  )
    return false
  created.delete(checkout)
  const { path, projectPath } = receipt
  const { git } = guard
  const storage = git.storage
  if (!storage || !path || insideWorkspace(projectPath, path)) return false
  // createWorktree can return a trailing slash that listWorktrees omits.
  const paths = [...new Set([path, path.replace(/\/+$/, '')])]
  const keys = paths.map((cwd) => JSON.stringify([git.daemon, cwd]))
  const releases: Array<() => void> = []
  let connection: ReturnType<typeof watchGitCheckout> | undefined
  try {
    for (const key of keys) {
      const release = beginGitOperation(key)
      if (!release) return false
      releases.push(release)
    }
    connection = watchGitCheckout(client, guard.current)
    const available = () => {
      if (
        !client.connected ||
        !connection?.current() ||
        workspaceInUse(task.id) ||
        guard.held([task.id], path) ||
        fileEditors.inUse(path) ||
        keys.some((key) => gitPanelFor(key)?.available() === false) ||
        paths.some((cwd) => checkoutNeedsRecovery(client, storage, git, cwd, [task.id])) ||
        storage.getItem(rewindRecordKey(git.rewindScope, task.id)) !== null
      )
        return false
      for (const draft of guard.drafts()) if (references(draft, path)) return false
      return true
    }
    const head = await receipt.head
    if (!head || !available()) return false
    if ((await detachedHead(client, projectPath, path, true)) !== head || !available()) return false
    const catalog = await client.request({ type: 'loadTaskState' })
    if (
      catalog.type !== 'taskState' ||
      !catalog.projects.some(
        (project) => project.id === task.project_id && project.path === projectPath,
      ) ||
      catalog.projects.some((project) => insideWorkspace(project.path, path)) ||
      catalog.sessions.some((row) => row.id === task.id || references(row, path)) ||
      !available()
    )
      return false
    const result = await client.request({
      type: 'workspace',
      operation: { type: 'removeWorktree', path, force: false },
    })
    return result.type === 'workspace' && result.result.type === 'ack'
  } catch {
    // Keep the checkout on any uncertainty, including a dirty-file refusal.
    return false
  } finally {
    connection?.stop()
    for (const release of releases) release()
  }
}
