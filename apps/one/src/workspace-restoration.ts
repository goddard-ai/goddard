import { beginGitOperation } from './git-operation'
import { invalidateCheckout } from './workspace-invalidation'
import type { AgentSession, ResponsePayload, WakuClient } from '@waku/client'
import { isProjectlessPath, restorableProjectlessPath } from './projectless'

export type WorkspaceContext = {
  daemon?: string
  client: WakuClient
  current: () => boolean
  clientId: string
  generation: () => number
}

export function requireConnection(context: WorkspaceContext) {
  if (!context.current() || !context.client.connected)
    throw new Error('The daemon connection changed.')
}

/** The workspace belongs to the daemon host, which may have a different filesystem. */
export async function restoreTaskWorkspace(
  context: WorkspaceContext,
  task: AgentSession,
  catalog: Extract<ResponsePayload, { type: 'taskState' }>,
  activate: (restored: AgentSession) => Promise<AgentSession>,
): Promise<AgentSession> {
  requireConnection(context)
  const { client } = context
  const project = catalog.projects.find((item) => item.id === task.project_id)
  if (!project) throw new Error('The task project is unavailable.')
  const workspace = task.workspace
  if (workspace?.kind !== 'worktree') {
    if (isProjectlessPath(project.path, catalog.projectlessRoot)) {
      const created = await restoreProjectless(client, project.path)
      requireConnection(context)
      const activated = await activate(task)
      if (created) invalidateCheckout(client, project.path, task.id)
      return activated
    }
    return activate(task)
  }
  if (workspace.adoptedBy) throw new Error('This worktree belongs to another task.')
  const checkout = JSON.stringify([context.daemon ?? 'local', workspace.path])
  const release = beginGitOperation(checkout)
  if (!release) throw new Error('Another Git operation is still running.')
  try {
    return await restoreWorktree(context, task, workspace, project.path, activate)
  } finally {
    release()
    invalidateCheckout(client, workspace.path, task.id)
  }
}

async function restoreWorktree(
  context: WorkspaceContext,
  task: AgentSession,
  workspace: Extract<AgentSession['workspace'], { kind: 'worktree' }>,
  projectPath: string,
  activate: (restored: AgentSession) => Promise<AgentSession>,
): Promise<AgentSession> {
  const { client } = context
  const archive = `refs/waku/session-${task.id}-archive`
  const hasArchive = await client.request({
    type: 'workspace',
    operation: { type: 'hasRef', cwd: projectPath, git_ref: archive },
  })
  if (
    hasArchive.type !== 'workspace' ||
    hasArchive.result.type !== 'bool' ||
    typeof hasArchive.result.value !== 'boolean'
  )
    throw new Error('Could not check the task workspace snapshot.')
  let baseRef: string | null = archive
  if (!hasArchive.result.value) {
    requireConnection(context)
    const turns = await client.request({
      type: 'workspace',
      operation: { type: 'sessionTurnRefs', cwd: projectPath, session_id: task.id },
    })
    if (turns.type !== 'workspace' || turns.result.type !== 'turnRefs')
      throw new Error('Could not check the task checkpoints.')
    const latest = turns.result.turn_counts.reduce<number | null>(
      (highest, turn) => (highest == null || turn > highest ? turn : highest),
      null,
    )
    baseRef = latest == null ? null : `refs/waku/session-${task.id}-turn-${latest}`
  }
  const result = await ensureCheckout(context, projectPath, workspace, baseRef)
  if (!result.created) return activate(task)
  const branch = result.branch ?? null
  const restored =
    (workspace.branch ?? null) === branch
      ? task
      : await saveRestoredBranch(context, task, workspace, branch)
  // Keep the snapshot if restoring placement fails or its reply is lost.
  // Existing checkouts and turn checkpoint refs never consume an archive.
  const saved = await activate(restored)
  if (
    saved.project_id !== task.project_id ||
    saved.workspace?.kind !== 'worktree' ||
    saved.workspace.path !== workspace.path ||
    saved.workspace.adoptedBy ||
    (saved.workspace.branch ?? null) !== branch
  )
    throw new Error('The restored workspace changed elsewhere.')
  if (baseRef === archive && context.current() && client.connected) {
    await client
      .request({
        type: 'workspace',
        operation: { type: 'deleteRef', cwd: projectPath, git_ref: archive },
      })
      .catch(() => {
        // Snapshot cleanup is best effort after activation is confirmed.
      })
  }
  return saved
}

async function saveRestoredBranch(
  context: WorkspaceContext,
  task: AgentSession,
  workspace: Extract<AgentSession['workspace'], { kind: 'worktree' }>,
  branch: string | null,
) {
  const { client } = context
  const previous = {
    type: 'workspace' as const,
    workspace,
    moved_from: task.workspace_moved_from ?? null,
  }
  const changed = await client.request({
    type: 'applySidebarIntent',
    intent: {
      client_id: context.clientId,
      generation: context.generation(),
      operation_id: crypto.randomUUID(),
      expected_revision: task.metadata_revision ?? 0,
      expected: { type: 'task', id: task.id, edit: previous },
      edit: {
        type: 'task',
        id: task.id,
        edit: { ...previous, workspace: { ...workspace, branch } },
      },
    },
  })
  requireConnection(context)
  if (changed.type !== 'sidebarIntent' || changed.result.type !== 'task')
    throw new Error(
      changed.type === 'sidebarIntent' && changed.result.type === 'blocked'
        ? changed.result.reason
        : 'Could not save the restored worktree.',
    )
  const saved = changed.result.session
  if (
    saved.id !== task.id ||
    saved.project_id !== task.project_id ||
    saved.workspace?.kind !== 'worktree' ||
    saved.workspace.path !== workspace.path ||
    saved.workspace.adoptedBy ||
    (saved.workspace.branch ?? null) !== branch ||
    (saved.archived_at ?? null) !== (task.archived_at ?? null)
  )
    throw new Error('The restored workspace changed elsewhere.')
  return saved
}

async function restoreProjectless(client: WakuClient, path: string) {
  const result = await client.request({
    type: 'workspace',
    operation: { type: 'restoreProjectlessWorkspace', path },
  })
  // False means the directory was already present.
  if (
    result.type !== 'workspace' ||
    result.result.type !== 'bool' ||
    typeof result.result.value !== 'boolean'
  )
    throw new Error('Could not restore the archived chat workspace.')
  return result.result.value
}

async function ensureCheckout(
  context: WorkspaceContext,
  projectPath: string,
  workspace: Extract<AgentSession['workspace'], { kind: 'worktree' }>,
  baseRef: string | null,
) {
  const { client } = context
  requireConnection(context)
  const result = await client.request({
    type: 'workspace',
    operation: {
      type: 'ensureWorktree',
      project_path: projectPath,
      path: workspace.path,
      branch: workspace.branch ?? null,
      base_ref: baseRef,
    },
  })
  if (
    result.type !== 'workspace' ||
    result.result.type !== 'worktreeEnsured' ||
    typeof result.result.created !== 'boolean' ||
    (result.result.created &&
      result.result.branch !== null &&
      typeof result.result.branch !== 'string')
  )
    throw new Error('Could not restore the task worktree.')
  requireConnection(context)
  return result.result
}

// A directory may disappear between visits, even if the task was never archived.
export async function ensurePromptWorkspace(
  client: WakuClient,
  task: AgentSession,
  projectPath: string,
  projectlessRoot: string | null | undefined,
  previousTurn: number,
  check?: () => void,
) {
  const workspace = task.workspace
  if (workspace?.kind !== 'worktree') {
    if (restorableProjectlessPath(projectPath, projectlessRoot)) {
      check?.()
      const created = await restoreProjectless(client, projectPath)
      check?.()
      if (created) invalidateCheckout(client, projectPath, task.id)
    }
    return null
  }
  const context: WorkspaceContext = {
    client,
    current: () => {
      check?.()
      return true
    },
    clientId: crypto.randomUUID(),
    generation: () => 1,
  }
  requireConnection(context)
  const archive = `refs/waku/session-${task.id}-archive`
  const lookup = await client
    .request({
      type: 'workspace',
      operation: { type: 'hasRef', cwd: projectPath, git_ref: archive },
    })
    .catch(() => null)
  const archived =
    lookup?.type === 'workspace' && lookup.result.type === 'bool' && lookup.result.value
  const baseRef = archived ? archive : `refs/waku/session-${task.id}-turn-${previousTurn}`
  const result = await ensureCheckout(context, projectPath, workspace, baseRef)
  let restored: AgentSession | null = null
  if (result.created) {
    const branch = result.branch ?? null
    if ((workspace.branch ?? null) !== branch) {
      requireConnection(context)
      const saved = await saveRestoredBranch(context, task, workspace, branch)
      restored = { ...task, workspace: saved.workspace, metadata_revision: saved.metadata_revision }
    } else restored = task
    invalidateCheckout(client, workspace.path, task.id)
  }
  // Unlike unarchive, a live send consumes even a stale archive left beside
  // an existing checkout so it cannot shadow a newer turn checkpoint later.
  if (archived) {
    requireConnection(context)
    await client
      .request({
        type: 'workspace',
        operation: { type: 'deleteRef', cwd: projectPath, git_ref: archive },
      })
      .catch(() => {})
    requireConnection(context)
  }
  return restored
}
