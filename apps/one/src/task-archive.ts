import { checkRosterArchive, type RosterArchive } from './roster-archive'
import { recordOperation } from './action-journal'
import { clearLandingFollowUp } from './landing-follow-up'
import { stopAttachedRuntime } from './stop-recovering-task'
import { insideWorkspace } from './archive-cleanup'
import type { RemoteQueue } from './remote-follow-ups'
import { ownsSideChat } from './side-chat'
import { retireWorkspace, withWorkspaceUse, workspaceInUse } from './workspace-use'
import {
  requireConnection,
  restoreTaskWorkspace,
  type WorkspaceContext,
} from './workspace-restoration'
import type { AgentSession, ArchivePreview } from '@waku/client'
import { sidebarTaskDormant, sidebarTaskVisible } from './sidebar-tasks'

export type ArchiveChoice = boolean | 'clean' | 'agent'
export type ArchiveWarning = {
  canClean?: boolean
  canAskAgent?: boolean
  task: AgentSession
  busy: boolean
  preview: ArchivePreview
  sweep?: boolean
}
type CleanupQueue = Pick<RemoteQueue, 'allowsComposerSend' | 'enqueueArchiveCleanup'>
export type ArchiveContext = WorkspaceContext & {
  confirm: (warning: ArchiveWarning) => Promise<ArchiveChoice>
  queue?: () => CleanupQueue | Promise<CleanupQueue | null> | null
  inspecting?: (active: boolean) => void
  committedOnly?: () => void
}

export function archivableTask(task: AgentSession) {
  return !task.boss_managed && !task.friend_peer_id && sidebarTaskVisible(task)
}

async function freshTask(context: WorkspaceContext, expected: AgentSession, archiving = false) {
  requireConnection(context)
  const response = await context.client.request({ type: 'loadTaskState' })
  requireConnection(context)
  if (response.type !== 'taskState') throw new Error('Could not check the current task.')
  const task = response.sessions.find((row) => row.id === expected.id)
  if (
    !task ||
    task.metadata_revision !== expected.metadata_revision ||
    (task.archived_at ?? null) !== (expected.archived_at ?? null) ||
    task.project_id !== expected.project_id ||
    JSON.stringify(task.workspace) !== JSON.stringify(expected.workspace)
  )
    throw new Error('The task changed elsewhere. Refresh before trying again.')
  // The archive intent removes child sessions and retires their runtimes
  // in the daemon. Never delete them before a confirmation or a blocked edit.
  for (const child of response.sessions) {
    if (child.side_chat_of !== task.id || child.archived_at != null) continue
    if (!archiving || !child.id || !ownsSideChat(task, child))
      throw new Error('Close this task’s side chats before continuing.')
    if (workspaceInUse(child.id)) throw new Error('Wait for the side chat to finish sending.')
  }
  return { task, catalog: response }
}

async function saveArchive(
  context: WorkspaceContext,
  task: AgentSession,
  archivedAt: number | null,
) {
  requireConnection(context)
  const response = await context.client.request({
    type: 'applySidebarIntent',
    intent: {
      client_id: context.clientId,
      generation: context.generation(),
      operation_id: crypto.randomUUID(),
      expected_revision: task.metadata_revision ?? 0,
      expected: {
        type: 'task',
        id: task.id,
        edit: { type: 'archive', archived_at: task.archived_at ?? null },
      },
      edit: { type: 'task', id: task.id, edit: { type: 'archive', archived_at: archivedAt } },
    },
  })
  if (response.type !== 'sidebarIntent' || response.result.type !== 'task')
    throw new Error(
      response.type === 'sidebarIntent' && response.result.type === 'blocked'
        ? response.result.reason
        : 'The daemon did not confirm the archive change.',
    )
  const saved = response.result.session
  if (saved.id !== task.id || (saved.archived_at ?? null) !== archivedAt)
    throw new Error('The daemon returned a different archive state.')
  recordOperation(context.client, task, archivedAt === null ? 'unarchive' : 'archive')
  clearLandingFollowUp(context.client, task.id)
  return saved
}

function busy(task: AgentSession) {
  return !['idle', 'failed'].includes(task.status)
}

async function runtime(context: ArchiveContext, task: AgentSession) {
  requireConnection(context)
  const [result, detail] = await Promise.all([
    context.client.request({ type: 'attachSession' }, task.id),
    context.client.request({ type: 'hydrateSession', sessionId: task.id }),
  ])
  if (result.type !== 'sessionRuntime' || !result.runtimeId)
    throw new Error('The task has no active runtime.')
  const turnId =
    detail.type === 'session' && detail.session?.id === task.id
      ? detail.session.turns.at(-1)?.id
      : undefined
  if (!turnId) throw new Error('Could not identify the active turn.')
  return { runtimeId: result.runtimeId, turnId }
}

function exclusiveWorktree(
  task: AgentSession,
  catalog: Awaited<ReturnType<typeof freshTask>>['catalog'],
) {
  const workspace = task.workspace
  return (
    workspace?.kind === 'worktree' &&
    !workspace.borrowed &&
    !workspace.adoptedBy &&
    !catalog.projects.some((project) => insideWorkspace(project.path, workspace.path)) &&
    !catalog.sessions.some(
      (other) =>
        other.id !== task.id &&
        other.workspace?.kind === 'worktree' &&
        insideWorkspace(other.workspace.path, workspace.path),
    )
  )
}

async function requestAgentCleanup(context: ArchiveContext, expected: AgentSession) {
  const queue = await context.queue?.()
  requireConnection(context)
  const reply = await context.client.request({ type: 'hydrateSession', sessionId: expected.id })
  requireConnection(context)
  const task = reply.type === 'session' && reply.session
  if (
    !task ||
    task.id !== expected.id ||
    task.project_id !== expected.project_id ||
    task.metadata_revision !== expected.metadata_revision ||
    task.archived_at != null ||
    task.quarantined ||
    task.boss_managed ||
    task.workspace?.kind !== 'worktree' ||
    task.workspace.adoptedBy ||
    JSON.stringify(task.workspace) !== JSON.stringify(expected.workspace) ||
    (task.history_generation ?? 0) !== (expected.history_generation ?? 0) ||
    !!task.incognito !== !!expected.incognito
  )
    throw new Error('The worktree task changed. Review it before asking for cleanup.')
  if (!queue?.allowsComposerSend(task.id, context.client))
    throw new Error('The task queue is unavailable.')
  await queue.enqueueArchiveCleanup(task)
}

async function prepareRetirement(
  context: ArchiveContext,
  selected: AgentSession,
  sweep: boolean,
  days: number | null,
  roster?: RosterArchive,
) {
  let { task, catalog } = await freshTask(context, selected, !sweep)
  if (roster) {
    await checkRosterArchive(context.client, task, roster, context.current)
    // A queued shell may have no transcript or workspace to retire.
    if (roster.type === 'cancelled' && !sidebarTaskVisible(task) && !busy(task)) return task
    if (roster.type === 'plan' && !sidebarTaskVisible(task)) throw new Error('This plan has not started.')
  } else if (!archivableTask(task)) throw new Error('This task cannot be archived here.')
  if (sweep && sidebarTaskDormant(task, Math.floor(Date.now() / 1000), days))
    throw new Error('The task is already dormant.')
  let preview: ArchivePreview = { files: [], unpushed_commits: [] }
  if (task.workspace?.kind === 'worktree') {
    context.inspecting?.(true)
    try {
      const result = await context.client.request({
        type: 'workspace',
        operation: {
          type: 'inspectArchivePreview',
          cwd: task.workspace.path,
          base: task.workspace.baseBranch ?? null,
          eligibility_only: false,
        },
      })
      if (
        result.type !== 'workspace' ||
        result.result.type !== 'archivePreview' ||
        !result.result.preview
      )
        throw new Error('Archive safety check failed.')
      preview = result.result.preview
      const refreshed = await freshTask(context, task, !sweep)
      task = refreshed.task
      catalog = refreshed.catalog
    } finally {
      context.inspecting?.(false)
    }
  }
  const active = busy(task) ? await runtime(context, task) : null
  requireConnection(context)
  if (active || preview.files.length || preview.unpushed_commits.length) {
    const canClean = !roster && !sweep && !!preview.files.length && exclusiveWorktree(task, catalog)
    const canAskAgent =
      !roster && !sweep &&
      !!context.queue &&
      !task.quarantined &&
      task.workspace?.kind === 'worktree' &&
      !task.workspace.adoptedBy &&
      !!(preview.files.length || preview.unpushed_commits.length)
    const choice = await context.confirm({
      task,
      busy: !!active,
      preview,
      ...(sweep ? { sweep: true } : {}),
      ...(canClean ? { canClean } : {}),
      ...(canAskAgent ? { canAskAgent } : {}),
    })
    if (!choice) return null
    const { task: latest, catalog: fresh } = await freshTask(context, task, !sweep)
    if (choice === 'agent') {
      if (!canAskAgent || (latest.history_generation ?? 0) !== (task.history_generation ?? 0))
        throw new Error('The task is unavailable for cleanup.')
      await requestAgentCleanup(context, latest)
      return null
    }
    if (choice === 'clean') {
      if (!canClean || !exclusiveWorktree(latest, fresh))
        throw new Error('This worktree can no longer be cleaned.')
      context.committedOnly?.()
    }
    if (roster) await checkRosterArchive(context.client, latest, roster, context.current)
    if (busy(latest)) {
      const running = await runtime(context, latest)
      if (
        !active ||
        latest.last_reply_at !== task.last_reply_at ||
        running.runtimeId !== active.runtimeId ||
        running.turnId !== active.turnId
      )
        throw new Error('The running turn changed. Review the task before archiving.')
      requireConnection(context)
      await stopAttachedRuntime(context.client, task.id, active.runtimeId)
    }
    task = latest
  }
  return task
}

// Only an actual archive receipt from this client can undo a managed archive.
// Restoring metadata never sends a Boss resume or summon command.
const managedReceipts = new WeakMap<AgentSession, ArchiveContext['client']>()

export async function archiveTask(context: ArchiveContext, selected: AgentSession, roster?: RosterArchive) {
  const task = await prepareRetirement(context, selected, false, null, roster)
  if (!task) return null
  if (roster) await checkRosterArchive(context.client, task, roster, context.current)
  const saved = await saveArchive(context, task, Math.floor(Date.now() / 1000))
  if (roster) managedReceipts.set(saved, context.client)
  return saved
}

export async function sweepTask(
  context: ArchiveContext,
  selected: AgentSession,
  days: number | null,
) {
  const task = await prepareRetirement(context, selected, true, days)
  if (!task) return null
  requireConnection(context)
  const attached = await context.client.request({ type: 'attachSession' }, task.id)
  if (attached.type !== 'sessionRuntime') throw new Error('Could not check the task runtime.')
  if (attached.runtimeId) {
    requireConnection(context)
    const closed = await context.client.request(
      { type: 'closeSession' },
      task.id,
      attached.runtimeId,
    )
    if (closed.type !== 'ack') throw new Error('Could not close the task runtime.')
  }
  requireConnection(context)
  const placement = {
    type: 'placement' as const,
    dormant_at: task.dormant_at ?? null,
    dormant_exempt_until: task.dormant_exempt_until ?? null,
    pinned_at: task.pinned_at ?? null,
  }
  const now = Math.floor(Date.now() / 1000)
  const response = await context.client.request({
    type: 'applySidebarIntent',
    intent: {
      client_id: context.clientId,
      generation: context.generation(),
      operation_id: crypto.randomUUID(),
      expected_revision: task.metadata_revision ?? 0,
      expected: { type: 'task', id: task.id, edit: placement },
      edit: {
        type: 'task',
        id: task.id,
        edit: { ...placement, dormant_at: now, dormant_exempt_until: null, pinned_at: null },
      },
    },
  })
  if (response.type !== 'sidebarIntent' || response.result.type !== 'task')
    throw new Error(
      response.type === 'sidebarIntent' && response.result.type === 'blocked'
        ? response.result.reason
        : 'Could not sweep the task.',
    )
  const saved = response.result.session
  if (
    saved.id !== task.id ||
    saved.archived_at != null ||
    saved.dormant_at == null ||
    saved.pinned_at != null ||
    saved.dormant_exempt_until != null
  )
    throw new Error('The daemon returned a different task placement.')
  return saved
}

export async function removeArchivedTask(context: WorkspaceContext, expected: AgentSession) {
  if (expected.archived_at == null) throw new Error('This task is no longer archived.')
  const removed = await retireWorkspace([expected.id], async () => {
    const { task } = await freshTask(context, expected)
    if (task.boss_managed || task.friend_peer_id || task.side_chat_of ||
        (task.status !== 'idle' && task.status !== 'failed') ||
        task.updated_at !== expected.updated_at || task.history_generation !== expected.history_generation)
      throw new Error('This archived task changed or is still in use.')
    requireConnection(context)
    const reply = await context.client.request({ type: 'removeSession' }, task.id)
    if (reply.type !== 'ack') throw new Error('Could not remove the archived task.')
  })
  if (!removed) throw new Error('This task’s workspace is in use.')
}

export function undoTaskArchive(context: WorkspaceContext, receipt: AgentSession) {
  return withWorkspaceUse(receipt.id, () => restoreArchive(context, receipt))
}

async function restoreArchive(context: WorkspaceContext, receipt: AgentSession) {
  if (receipt.archived_at == null) throw new Error('Missing archive receipt.')
  const { task, catalog } = await freshTask(context, receipt)
  if ((task.boss_managed && managedReceipts.get(receipt) !== context.client) || task.friend_peer_id || task.side_chat_of)
    throw new Error('This task cannot be restored here.')
  return restoreTaskWorkspace(context, task, catalog, restored => saveArchive(context, restored, null))
}
