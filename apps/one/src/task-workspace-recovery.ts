import {
  sameSessionRuntimeOptions,
  type AgentSession,
  type RepoWorktree,
  type SessionWorkspace,
  type WakuClient,
} from '@waku/client'
import { watchGitCheckout } from './git-operation'
import { listExistingWorktrees } from './workspace-picker'
import { invalidateCheckout } from './workspace-invalidation'
import { retireWorkspace } from './workspace-use'

type Assignment = Exclude<SessionWorkspace, { kind: 'newWorktree' }>
type Repair = { entry: RepoWorktree; restore: false } | { restore: true }
export type RepairReceipt = { checkout: string; projectPath: string }
type RecoveryEvent = {
  id: string
  required: boolean
  repaired?: RepairReceipt
  recreated?: boolean
  handled?: boolean
}
const listeners = new WeakMap<WakuClient, Set<(event: RecoveryEvent) => void>>()

export function watchTaskRecovery(client: WakuClient, listener: (event: RecoveryEvent) => void) {
  const group = listeners.get(client) ?? new Set()
  listeners.set(client, group)
  group.add(listener)
  return () => {
    group.delete(listener)
  }
}

function publish(client: WakuClient, id: string, required: boolean, repaired?: RepairReceipt) {
  const event: RecoveryEvent = { id, required, repaired }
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
      path: repair && !repair.restore ? repair.entry.path : null,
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
  return confirmAssignment(prior, workspace, reply.type === 'session' ? reply.session : null)
}

function confirmAssignment(prior: AgentSession, workspace: Assignment, task?: AgentSession | null) {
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
        !!task.workspace.borrowed !== !!workspace.borrowed ||
        (task.workspace.baseBranch ?? null) !== (workspace.baseBranch ?? null) ||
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

// Another client or a repair whose reply was lost may have committed the
// assignment already. Refresh that task without assuming which request won.
function reconcileAssignment(
  client: WakuClient,
  prior: AgentSession,
  latest: AgentSession | null | undefined,
  project: string,
) {
  if (!latest || latest.detail_loaded === false || !sameTask(prior, latest)) return
  const workspace = latest.workspace
  if (
    !workspace ||
    workspace.kind === 'newWorktree' ||
    (workspace.kind === 'worktree' && (!workspace.path || workspace.adoptedBy))
  )
    return
  invalidateCheckout(client, workspace.kind === 'worktree' ? workspace.path : project, prior.id)
  publish(client, prior.id, false)
  throw new RecoveryNoticeError(
    'The checkout changed. Review the assigned working directory before continuing.',
  )
}

export async function repairTaskWorkspace(
  client: WakuClient,
  task: AgentSession,
  project: string,
  choice: Repair,
  current: () => boolean,
) {
  const visit = watchGitCheckout(client, current)
  try {
    await repairDuringVisit(client, task, project, choice, visit.current)
  } finally {
    visit.stop()
  }
}

async function repairDuringVisit(
  client: WakuClient,
  task: AgentSession,
  project: string,
  choice: Repair,
  current: () => boolean,
) {
  const check = () => {
    if (!current() || !client.connected) throw new Error('The selected task changed.')
  }
  async function checkProject() {
    check()
    const catalog = await client.request({ type: 'loadTaskState' })
    check()
    if (
      catalog.type !== 'taskState' ||
      !catalog.projects.some(
        (p) => p.id === task.project_id && p.path === project && p.kind !== 'friends',
      )
    )
      throw new Error('The task project changed.')
  }
  let repaired: RepairReceipt | undefined
  const acquired = await retireWorkspace([task.id], async () => {
    await checkProject()
    check()
    if (!choice.restore) {
      const { entry } = choice
      const rows = await listExistingWorktrees(client, project)
      check()
      const matches = rows.filter((row) => row.path === entry.path)
      const selected = matches[0]
      if (
        !entry.path ||
        matches.length !== 1 ||
        !selected ||
        selected.isMain !== entry.isMain ||
        selected.head !== entry.head ||
        (selected.branch ?? null) !== (entry.branch ?? null)
      )
        throw new Error('The worktree changed. Select it again.')
    }
    const result = await client.request({ type: 'hydrateSession', sessionId: task.id })
    check()
    const live = result.type === 'session' ? result.session : null
    if (task.workspace?.kind === 'newWorktree') reconcileAssignment(client, task, live, project)
    if (
      !live ||
      live.detail_loaded === false ||
      !sameTask(task, live) ||
      live.workspace?.kind !== 'newWorktree' ||
      task.workspace?.kind !== 'newWorktree' ||
      (task.workspace.baseBranch ?? null) !== (live.workspace.baseBranch ?? null) ||
      !['idle', 'failed'].includes(live.status)
    )
      throw new Error('The task or checkout changed. Reopen it before repairing.')
    let saved: AgentSession
    let workspace: Assignment
    let cwd: string
    try {
      workspace = await assignment(client, live.id, choice)
      // The daemon can spend time recreating a snapshot. A local assignment
      // carries no path, so re-read its project before constructing context.
      await checkProject()
      check()
      saved = await confirm(client, live, workspace)
      check()
      cwd = workspace.kind === 'worktree' ? workspace.path : project
      if (
        choice.restore
          ? workspace.kind !== 'worktree' || workspace.borrowed
          : choice.entry.isMain
            ? workspace.kind !== 'local'
            : workspace.kind !== 'worktree' || workspace.path !== choice.entry.path
      )
        throw new Error('The daemon assigned a different checkout.')
    } catch (cause) {
      // A failed reply can follow a committed assignment. Read back once,
      // without reissuing the repair or writing stale provider context.
      check()
      const reply = await client
        .request({ type: 'hydrateSession', sessionId: live.id })
        .catch(() => null)
      check()
      reconcileAssignment(client, live, reply?.type === 'session' ? reply.session : null, project)
      throw cause
    }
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
      // The daemon may preserve a provider-switch handoff over our edit.
      // An echoed task ID alone does not confirm the reminder was accepted.
      if (reply.type !== 'taskStateSaved') throw new Error('Missing task acknowledgement.')
      const echoed = confirmAssignment(
        saved,
        workspace,
        reply.sessions.find((entry) => entry.id === saved.id),
      )
      if (echoed.pending_provider_context !== context) throw new Error('Missing recovery reminder.')
      if (current() && client.connected)
        repaired = {
          checkout: JSON.stringify(echoed.workspace ?? { kind: 'local' }),
          projectPath: project,
        }
    } catch {
      throw new RecoveryNoticeError(
        'The checkout was recovered, but the provider may need a reminder to inspect the new working directory.',
      )
    } finally {
      invalidateCheckout(client, cwd, saved.id)
      if (!repaired) publish(client, saved.id, false)
    }
  })
  if (!acquired) throw new Error('Wait for the current task operation to finish.')
  // The queue can reacquire the workspace only after retirement finishes.
  if (repaired)
    publish(client, task.id, false, current() && client.connected ? repaired : undefined)
}

export class RecoveryNoticeError extends Error {}

export function reportRecreatedWorktree(client: WakuClient, id: string) {
  listeners.get(client)?.forEach((listener) => listener({ id, required: false, recreated: true }))
}
