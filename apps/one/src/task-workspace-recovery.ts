import {
  sameSessionRuntimeOptions,
  type AgentSession,
  type SessionWorkspace,
  type WakuClient,
} from '@waku/client'
import { invalidateCheckout } from './workspace-invalidation'
import { retireWorkspace } from './workspace-use'

type Assignment = Exclude<SessionWorkspace, { kind: 'newWorktree' }>
type Repair = { path: string; restore: false } | { path: null; restore: true }
type RecoveryEvent = { id: string; required: boolean; recreated?: boolean; handled?: boolean }
const listeners = new WeakMap<WakuClient, Set<(event: RecoveryEvent) => void>>()

export function watchTaskRecovery(client: WakuClient, listener: (event: RecoveryEvent) => void) {
  const group = listeners.get(client) ?? new Set()
  listeners.set(client, group)
  group.add(listener)
  return () => {
    group.delete(listener)
  }
}

function publish(client: WakuClient, id: string, required: boolean) {
  const event: RecoveryEvent = { id, required }
  listeners.get(client)?.forEach((listener) => listener(event))
  return event.handled
}

export class WorkspaceRecoveryRequired extends Error {
  constructor(readonly announced = false) {
    super("This task's workspace needs to be recovered. Your prompt has been kept.")
  }
}

async function assignment(client: WakuClient, id: string, repair?: Repair): Promise<Assignment> {
  const response = await client.request({
    type: 'workspace',
    operation: {
      type: 'recoverTaskWorkspace',
      session_id: id,
      path: repair?.path ?? null,
      restore: repair?.restore ?? false,
    },
  })
  const value =
    response.type === 'workspace' &&
    response.result.type === 'taskWorkspace' &&
    response.result.workspace
  if (
    !value ||
    !(value.kind === 'local' || (value.kind === 'worktree' && value.path && !value.adoptedBy))
  )
    throw new WorkspaceRecoveryRequired()
  return value
}

// Re-read the daemon's committed assignment before trusting the path for a
// checkpoint or provider invocation. Never save a stale transcript over it.
async function confirm(client: WakuClient, prior: AgentSession, workspace: Assignment) {
  const reply = await client.request({ type: 'hydrateSession', sessionId: prior.id })
  const task = reply.type === 'session' && reply.session
  if (
    !task ||
    task.detail_loaded === false ||
    !sameTask(prior, task) ||
    task.status !== prior.status ||
    task.turns.at(-1)?.id !== prior.turns.at(-1)?.id ||
    task.turns.at(-1)?.status !== prior.turns.at(-1)?.status ||
    (task.workspace?.kind ?? 'local') !== workspace.kind ||
    (workspace.kind === 'worktree' &&
      (task.workspace?.kind !== 'worktree' ||
        task.workspace.path !== workspace.path ||
        task.workspace.adoptedBy ||
        (task.workspace.branch ?? null) !== (workspace.branch ?? null)))
  )
    throw new Error('The task changed during workspace recovery. Reopen it before sending.')
  return task
}

function sameTask(prior: AgentSession, task: AgentSession) {
  return (
    prior.id === task.id &&
    prior.project_id === task.project_id &&
    (prior.side_chat_of ?? null) === (task.side_chat_of ?? null) &&
    !!prior.incognito === !!task.incognito &&
    task.archived_at == null &&
    (prior.history_generation ?? 0) === (task.history_generation ?? 0) &&
    sameSessionRuntimeOptions(prior, task)
  )
}

export async function recoverAssignedWorkspace(
  client: WakuClient,
  task: AgentSession,
  check?: () => void,
) {
  check?.()
  let workspace: Assignment
  try {
    workspace = await assignment(client, task.id)
  } catch {
    check?.()
    throw new WorkspaceRecoveryRequired(publish(client, task.id, true))
  }
  check?.()
  const saved = await confirm(client, task, workspace)
  check?.()
  publish(client, task.id, false)
  return saved
}

export async function repairTaskWorkspace(
  client: WakuClient,
  task: AgentSession,
  project: string,
  choice: Repair,
  current: () => boolean,
) {
  const check = () => {
    if (!current() || !client.connected) throw new Error('The selected task changed.')
  }
  const acquired = await retireWorkspace([task.id], async () => {
    check()
    const catalog = await client.request({ type: 'loadTaskState' })
    check()
    if (
      catalog.type !== 'taskState' ||
      !catalog.projects.some((p) => p.id === task.project_id && p.path === project)
    )
      throw new Error('The task project changed.')
    const result = await client.request({ type: 'hydrateSession', sessionId: task.id })
    check()
    const live = result.type === 'session' && result.session
    if (
      !live ||
      !sameTask(task, live) ||
      live.workspace?.kind !== 'newWorktree' ||
      task.workspace?.kind !== 'newWorktree' ||
      (task.workspace.baseBranch ?? null) !== (live.workspace.baseBranch ?? null) ||
      !['idle', 'failed'].includes(live.status)
    )
      throw new Error('The task or checkout changed. Reopen it before repairing.')
    const workspace = await assignment(client, live.id, choice)
    check()
    const saved = await confirm(client, live, workspace)
    check()
    const cwd = workspace.kind === 'worktree' ? workspace.path : project
    // The daemon has already persisted the checkout. A failed context save
    // must still refresh the assignment and must never repeat the restore.
    const notice = `The task workspace has been recovered. Your working directory for this turn is ${cwd}. Inspect current files before continuing; paths from earlier turns may point to an older checkout.`
    const context = [saved.pending_provider_context, notice].filter(Boolean).join('\n\n')
    try {
      const reply = await client.request({
        type: 'saveTaskState',
        projects: [],
        liveSessionIds: [saved.id],
        sessions: [{ ...saved, pending_provider_context: context }],
        sessionTails: [],
      })
      if (reply.type !== 'taskStateSaved' || !reply.sessions.some((entry) => entry.id === saved.id))
        throw new Error('Missing task acknowledgement.')
    } catch {
      throw new RecoveryNoticeError(
        'The checkout was recovered, but the provider may need a reminder to inspect the new working directory.',
      )
    } finally {
      invalidateCheckout(client, cwd, saved.id)
      publish(client, saved.id, false)
    }
  })
  if (!acquired) throw new Error('Wait for the current task operation to finish.')
}

export class RecoveryNoticeError extends Error {}

export function reportRecreatedWorktree(client: WakuClient, id: string) {
  listeners.get(client)?.forEach((listener) => listener({ id, required: false, recreated: true }))
}
