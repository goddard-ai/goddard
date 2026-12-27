import { landingAcknowledgementKey } from './landing-receipt'
import { checkoutNeedsRecovery, rewindRecordKey } from './checkout-recovery'
import { beginGitOperation, gitPanelFor, pendingGitOperation } from './git-operation'
import type { AgentSession, ResponsePayload, WakuClient } from '@waku/client'
import { retireWorkspace, workspaceInUse } from './workspace-use'
import { isProjectlessPath } from './projectless'

type Catalog = Extract<ResponsePayload, { type: 'taskState' }>
type Target = {
  kind: 'worktree' | 'chat'
  path: string
  project: string
  versions: Array<[string, number, number | null, number | null, number]>
}
export type CleanupGuard = {
  git: {
    daemon: string
    storage: Pick<Storage, 'getItem'> | null
    rewindScope: string
    remoteScope?: string
  }
  committedOnly?: boolean
  projectPath: string
  beforeRemoval?: (ids: readonly string[]) => void
  recovered?: (id: string) => boolean
  current: () => boolean
  held: (ids: readonly string[], path: string) => boolean
  checkpoint: (id: string) => Promise<void>
}

function normalize(path: string) {
  return path.replace(/\\/g, '/').replace(/\/+$/, '')
}

export function insideWorkspace(path: string, root: string) {
  const child = normalize(path)
  const parent = normalize(root)
  return child === parent || child.startsWith(parent + '/')
}

type Retirement = 'archive' | 'sweep'

export function explicitlySwept(task: AgentSession) {
  return (
    task.archived_at == null &&
    task.dormant_at != null &&
    task.dormant_at >= task.updated_at &&
    task.pinned_at == null
  )
}

/** Only a confirmed retirement can authorize cleanup. Never infer ownership from a folder name. */
function targetFor(catalog: Catalog, receipt: AgentSession, retirement: Retirement): Target | null {
  const task = catalog.sessions.find((row) => row.id === receipt.id)
  if (
    !task ||
    (retirement === 'archive' ? task.archived_at == null : !explicitlySwept(task)) ||
    task.archived_at !== receipt.archived_at ||
    (retirement === 'sweep' && task.dormant_at !== receipt.dormant_at) ||
    task.metadata_revision !== receipt.metadata_revision ||
    task.project_id !== receipt.project_id ||
    JSON.stringify(task.workspace) !== JSON.stringify(receipt.workspace)
  )
    return null
  const project = catalog.projects.find((row) => row.id === task.project_id)
  if (!project) return null
  const worktree = task.workspace?.kind === 'worktree' ? task.workspace : null
  // Sweeping never archives a projectless chat or removes a user's checkout.
  if (retirement === 'sweep' && !worktree) return null
  const path = worktree?.path ?? project.path
  if (
    !path ||
    !normalize(path) ||
    normalize(path)
      .split('/')
      .some((part) => part === '.' || part === '..')
  )
    return null
  if (worktree) {
    if (worktree.adoptedBy || worktree.borrowed || insideWorkspace(project.path, path)) return null
  } else if (
    !catalog.projectlessRoot ||
    !isProjectlessPath(path, catalog.projectlessRoot) ||
    normalize(path) === normalize(catalog.projectlessRoot) ||
    (task.workspace && task.workspace.kind !== 'local')
  )
    return null
  if (
    catalog.projects.some((other) => other.id !== project.id && insideWorkspace(other.path, path))
  )
    return null
  const siblings = catalog.sessions.filter((row) =>
    worktree
      ? row.workspace?.kind === 'worktree' && insideWorkspace(row.workspace.path, path)
      : row.project_id === project.id ||
        (row.workspace?.kind === 'worktree' && insideWorkspace(row.workspace.path, path)),
  )
  if (
    !siblings.length ||
    siblings.some(
      (row) =>
        (row.archived_at == null && (retirement === 'archive' || !explicitlySwept(row))) ||
        row.boss_managed ||
        row.friend_peer_id ||
        row.side_chat_of ||
        row.queued_messages?.length ||
        !['idle', 'failed'].includes(row.status) ||
        (row.workspace?.kind === 'worktree' &&
          (row.workspace.borrowed ||
            row.workspace.adoptedBy ||
            row.workspace.path !== path ||
            row.project_id !== project.id)),
    )
  )
    return null
  return {
    kind: worktree ? 'worktree' : 'chat',
    path,
    project: project.path,
    versions: siblings
      .map((row): [string, number, number | null, number | null, number] => [
        row.id,
        row.metadata_revision ?? 0,
        row.archived_at ?? null,
        row.dormant_at ?? null,
        row.updated_at,
      ])
      .sort(([left], [right]) => left.localeCompare(right)),
  }
}

export async function cleanupArchivedWorkspace(
  client: WakuClient,
  receipt: AgentSession,
  guard: CleanupGuard,
) {
  return cleanupRetiredWorkspace(client, receipt, guard, 'archive')
}

export async function cleanupSweptWorkspace(
  client: WakuClient,
  receipt: AgentSession,
  guard: CleanupGuard,
) {
  return cleanupRetiredWorkspace(client, receipt, guard, 'sweep')
}

// A restarted client may have no landing subscription. Queue snapshots
// omit terminal results, so inspect the latest matching job before removal.
async function landingAllowsCleanup(
  client: WakuClient,
  git: CleanupGuard['git'],
  cwd: string,
  ids: readonly string[],
) {
  if (!client.landingQueueAvailable) return true
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'landingQueue', cwd },
  })
  if (response.type !== 'workspace' || response.result.type !== 'landingQueue') return false
  const { queueId, jobs } = response.result.snapshot
  const matching = jobs.filter(job =>
    normalize(job.cwd) === normalize(cwd) || (job.taskId !== null && ids.includes(job.taskId)),
  )
  if (matching.some(job =>
    job.queueId !== queueId || job.state === 'running' || job.state === 'queued',
  )) return false
  const latest = matching.sort((a, b) => b.sequence - a.sequence)[0]
  if (!latest || latest.state === 'canceled' || latest.kind !== 'land') return true
  const result = await client.request({
    type: 'workspace',
    operation: { type: 'landingJob', id: latest.id },
  })
  const job = result.type === 'workspace' && result.result.type === 'landingJob'
    ? result.result.job : null
  if (!job?.result || job.id !== latest.id || job.queueId !== queueId || job.cwd !== latest.cwd ||
      job.taskId !== latest.taskId || job.state !== 'finished' || job.kind !== 'land') return false
  if (job.result.type !== 'land' || !('conflict' in job.result.outcome)) return true
  const key = landingAcknowledgementKey(git.daemon, cwd, job.id, git.remoteScope)
  return git.storage?.getItem(key) === 'resolved'
}

async function cleanupRetiredWorkspace(
  client: WakuClient,
  receipt: AgentSession,
  guard: CleanupGuard,
  retirement: Retirement,
) {
  const current = () => guard.current() && client.connected
  async function inspect() {
    if (!current()) return null
    const state = await client.request({ type: 'loadTaskState' })
    if (state.type !== 'taskState') throw new Error('Could not check workspace ownership.')
    return targetFor(state, receipt, retirement)
  }
  const target = await inspect()
  if (!target || target.project !== guard.projectPath) return false
  if (
    guard.committedOnly &&
    (retirement !== 'archive' ||
      target.kind !== 'worktree' ||
      target.versions.length !== 1 ||
      target.versions[0]?.[0] !== receipt.id)
  )
    return false
  const { path } = target
  const ids = target.versions.map(([id]) => id)
  const { git } = guard
  const checkout = JSON.stringify([git.daemon, path])
  let release: (() => void) | null = null
  function checkoutReady() {
    const { storage } = git
    const panel = gitPanelFor(checkout)
    if (
      !storage ||
      (!release && pendingGitOperation(checkout)) ||
      (panel && !panel.available()) ||
      checkoutNeedsRecovery(client, storage, git, path, ids) ||
      ids.some(id => storage.getItem(rewindRecordKey(git.rewindScope, id)) !== null)
    ) {
      // A discard confirmation must not be reused for edits made during recovery.
      if (guard.committedOnly) throw new Error('The checkout is busy. Uncommitted files were kept.')
      return false
    }
    return true
  }
  const available = () => current() && !guard.held(ids, path) && !ids.some(workspaceInUse) && checkoutReady()
  async function quiet() {
    for (const id of ids) {
      if (!available()) return false
      const response = await client.request({ type: 'attachSession' }, id)
      if (response.type !== 'sessionRuntime' || response.runtimeId !== null) return false
    }
    if (!available() || JSON.stringify(await inspect()) !== JSON.stringify(target) || !available())
      return false
    if (target?.kind === 'worktree' && !(await landingAllowsCleanup(client, git, path, ids))) {
      if (guard.committedOnly) throw new Error('Check the landing. Uncommitted files were kept.')
      return false
    }
    return available()
  }
  if (!available()) return false
  for (const id of ids) {
    if (!available()) return false
    await guard.checkpoint(id)
    if (!available()) return false
    if (guard.recovered?.(id)) {
      // A new coordinator did not observe the previous process's turn.
      // Never invent a missing historical checkpoint from today's files.
      const detail = await client.request({ type: 'hydrateSession', sessionId: id })
      if (
        detail.type !== 'session' ||
        detail.session?.id !== id ||
        detail.session.detail_loaded === false
      )
        throw new Error('Could not verify the archived task history.')
      const turn = detail.session.turns.at(-1)
      if (turn && (turn.status === 'running' || !turn.checkpoint)) return false
    }
  }
  if (!(await quiet())) return false
  // Keep Git writers out between snapshot capture and the removal reply.
  release = beginGitOperation(checkout)
  if (!release) return false
  try {
    if (target.kind === 'worktree') {
      const listing = await client.request({
        type: 'workspace',
        operation: { type: 'listWorktrees', cwd: target.project, skip_status: true },
      })
      if (
        listing.type !== 'workspace' ||
        listing.result.type !== 'repoWorktrees' ||
        !listing.result.entries?.some(
          (row) => row.isMain === false && normalize(row.path) === normalize(path),
        )
      )
        return false
      for (const id of ids) {
        if (!available()) return false
        const git_ref = `refs/waku/session-${id}-archive`
        const capture = await client.request({
          type: 'workspace',
          operation: {
            type: guard.committedOnly ? 'captureCommittedRef' : 'captureRef',
            cwd: path,
            git_ref,
          },
        })
        if (capture.type !== 'workspace' || capture.result.type !== 'ack')
          throw new Error('Could not capture the archive snapshot.')
        if (!available()) return false
        const check = await client.request({
          type: 'workspace',
          operation: { type: 'hasRef', cwd: path, git_ref },
        })
        if (check.type !== 'workspace' || check.result.type !== 'bool' || check.result.value !== true)
          throw new Error('Could not verify the archive snapshot.')
      }
      if (!(await quiet())) return false
    }
    if (!available()) return false
    return await retireWorkspace(ids, async () => {
      if (!current() || guard.held(ids, path) || !checkoutReady()) throw new Error('The workspace is in use.')
      guard.beforeRemoval?.(ids)
      const response = await client.request({
        type: 'workspace',
        operation:
          target.kind === 'chat'
            ? { type: 'archiveProjectlessWorkspace', path }
            : { type: 'removeWorktree', path, force: true },
      })
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('The daemon did not confirm workspace cleanup.')
    })
  } finally {
    release()
  }
}
