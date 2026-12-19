import type { AgentSession, ArchivePreview, WakuClient } from '@waku/client'
import { sidebarTaskVisible } from './sidebar-tasks'

export type ArchiveWarning = { task: AgentSession; busy: boolean; preview: ArchivePreview }
export type ArchiveContext = {
  client: WakuClient
  current: () => boolean
  clientId: string
  generation: () => number
  confirm: (warning: ArchiveWarning) => Promise<boolean>
}

export function archivableTask(task: AgentSession) {
  return !task.boss_managed && !task.friend_peer_id && sidebarTaskVisible(task)
}

function connected(context: ArchiveContext) {
  if (!context.current() || !context.client.connected)
    throw new Error('The daemon connection changed.')
}

async function freshTask(context: ArchiveContext, expected: AgentSession) {
  connected(context)
  const response = await context.client.request({ type: 'loadTaskState' })
  connected(context)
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
  if (response.sessions.some((row) => row.side_chat_of === task.id && row.archived_at == null))
    throw new Error('Close this task’s side chats before archiving.')
  return task
}

async function saveArchive(context: ArchiveContext, task: AgentSession, archivedAt: number | null) {
  connected(context)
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
  return saved
}

function busy(task: AgentSession) {
  return !['idle', 'failed'].includes(task.status)
}

async function runtime(context: ArchiveContext, task: AgentSession) {
  connected(context)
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

export async function archiveTask(context: ArchiveContext, selected: AgentSession) {
  let task = await freshTask(context, selected)
  if (!archivableTask(task)) throw new Error('This task cannot be archived here.')
  let preview: ArchivePreview = { files: [], unpushed_commits: [] }
  if (task.workspace?.kind === 'worktree') {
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
    task = await freshTask(context, task)
  }
  const active = busy(task) ? await runtime(context, task) : null
  connected(context)
  if (active || preview.files.length || preview.unpushed_commits.length) {
    if (!(await context.confirm({ task, busy: !!active, preview }))) return null
    const latest = await freshTask(context, task)
    if (busy(latest)) {
      const running = await runtime(context, latest)
      if (
        !active ||
        latest.last_reply_at !== task.last_reply_at ||
        running.runtimeId !== active.runtimeId ||
        running.turnId !== active.turnId
      )
        throw new Error('The running turn changed. Review the task before archiving.')
      connected(context)
      const stopped = await context.client.request({ type: 'cancel' }, task.id, active.runtimeId)
      if (stopped.type !== 'ack') throw new Error('The daemon did not acknowledge stop.')
    }
    task = latest
  }
  return saveArchive(context, task, Math.floor(Date.now() / 1000))
}

export async function undoTaskArchive(context: ArchiveContext, receipt: AgentSession) {
  if (receipt.archived_at == null) throw new Error('Missing archive receipt.')
  const task = await freshTask(context, receipt)
  return saveArchive(context, task, null)
}
