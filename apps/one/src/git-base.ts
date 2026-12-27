import type { AgentSession, WakuClient } from '@waku/client'

export type BaseTarget = {
  branch: string
  destination: string
  original: string | null
  taskId: string
}
/** A compact catalog row represents a persisted task with existing history. */
export function hasTaskStarted(task: AgentSession) {
  return task.detail_loaded === false ||
    task.turns.length > 0 ||
    task.messages.length > 0 ||
    task.provider_cursor != null
}

export function picksWorktreeBase(task: AgentSession) {
  return task.workspace?.kind === 'worktree' && !task.workspace.borrowed &&
    !task.workspace.adoptedBy && !hasTaskStarted(task)
}

export function eligibleWorktree(task: AgentSession, rebaseCurrent = false) {
  const workspace = task.workspace
  return workspace?.kind === 'worktree' &&
    !workspace.adoptedBy &&
    task.archived_at == null &&
    (rebaseCurrent ||
      ((task.status === 'idle' || task.status === 'failed') && hasTaskStarted(task)))
    ? workspace
    : null
}

export async function baseChoices(client: WakuClient, cwd: string, base: string | null) {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'inspectBranchMetadata', cwd, identity_only: false },
  })
  const metadata =
    response.type === 'workspace' && response.result.type === 'branchMetadata'
      ? response.result.snapshot
      : null
  if (!metadata?.current) throw new Error('Check out a branch before changing base.')
  const branches = metadata.branches.filter(
    (row) => row.name !== metadata.current && row.name !== base,
  )
  return {
    branch: metadata.current,
    names: [
      ...(base ? [base] : []),
      ...branches
        .sort((a, b) => (b.last_commit_at ?? 0) - (a.last_commit_at ?? 0))
        .map((row) => row.name),
    ],
  }
}

export async function checkBaseOwner(client: WakuClient, cwd: string, target: BaseTarget) {
  const state = await client.request({ type: 'loadTaskState' })
  const task = state.type === 'taskState' && state.sessions.find((row) => row.id === target.taskId)
  const workspace = task && eligibleWorktree(task, target.original === target.destination)
  if (
    !workspace ||
    workspace.path !== cwd ||
    (workspace.baseBranch ?? null) !== target.original ||
    (workspace.branch && workspace.branch !== target.branch) ||
    !target.destination ||
    target.destination === target.branch
  )
    throw new Error('The worktree task changed. Review it before changing base.')
}

export async function saveBase(
  client: WakuClient,
  cwd: string,
  target: BaseTarget,
  requireCurrent?: () => void,
) {
  const state = await client.request({ type: 'loadTaskState' })
  if (state.type !== 'taskState') throw new Error('Could not reload worktree tasks.')
  const linked = state.sessions.filter(
    (task) => task.workspace?.kind === 'worktree' && task.workspace.path === cwd,
  )
  if (!linked.some((task) => task.id === target.taskId))
    throw new Error('The original worktree task moved.')
  for (const task of linked) {
    const workspace = task.workspace
    if (
      workspace?.kind !== 'worktree' ||
      (workspace.baseBranch !== target.destination &&
        (workspace.baseBranch ?? null) !== target.original) ||
      (task.id === target.taskId &&
        (workspace.adoptedBy || (workspace.branch && workspace.branch !== target.branch)))
    )
      throw new Error('A task workspace changed elsewhere.')
  }
  for (const task of linked) {
    const workspace = task.workspace
    if (workspace?.kind !== 'worktree' || workspace.path !== cwd) continue
    if (workspace.baseBranch === target.destination) continue
    const edit = {
      type: 'workspace' as const,
      workspace,
      moved_from: task.workspace_moved_from ?? null,
    }
    requireCurrent?.()
    const response = await client.request({
      type: 'applySidebarIntent',
      intent: {
        client_id: crypto.randomUUID(),
        generation: 1,
        operation_id: crypto.randomUUID(),
        expected_revision: task.metadata_revision ?? 0,
        expected: { type: 'task', id: task.id, edit },
        edit: {
          type: 'task',
          id: task.id,
          edit: { ...edit, workspace: { ...workspace, baseBranch: target.destination } },
        },
      },
    })
    const saved =
      response.type === 'sidebarIntent' && response.result.type === 'task'
        ? response.result.session
        : null
    if (
      saved?.id !== task.id ||
      saved.workspace?.kind !== 'worktree' ||
      saved.workspace.path !== cwd ||
      saved.workspace.baseBranch !== target.destination
    )
      throw new Error('Could not save the new worktree base.')
  }
}
