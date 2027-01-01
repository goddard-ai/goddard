import type { AgentSession, WakuClient } from '@waku/client'
import { supportsConversationHistoryEditing } from './response-fork'

export type RewindTarget = {
  taskId: string
  messageId: string
  turnId: string
  turnCount: number
  historyGeneration: number
  cwd: string
}

export function rewindTaskCwd(task: AgentSession, projectPath: string | null | undefined) {
  const workspace = task.workspace
  if (workspace?.kind === 'worktree') return workspace.adoptedBy ? null : workspace.path
  return workspace?.kind === 'newWorktree' ? null : (projectPath ?? null)
}

/** List the displayed turns for which the daemon can restore a checkpoint. */
export async function rewindableTurns(
  client: WakuClient,
  cwd: string,
  taskId: string,
  turnCounts: readonly number[],
): Promise<Set<number>> {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'sessionTurnRefs', cwd, session_id: taskId },
  })
  if (response.type !== 'workspace' || response.result.type !== 'turnRefs')
    throw new Error('Could not check the rewind checkpoints.')
  const previous = new Set(response.result.turn_counts)
  const available = new Set<number>()
  const missing: number[] = []
  for (const count of new Set(turnCounts)) {
    if (!Number.isSafeInteger(count) || count < 1) continue
    if (previous.has(count - 1)) available.add(count)
    else missing.push(count)
  }
  let index = 0
  await Promise.all(
    Array.from({ length: Math.min(4, missing.length) }, async () => {
      while (index < missing.length) {
        const count = missing[index++]!
        try {
          if (await hasRef(client, cwd, `refs/waku/session-${taskId}-turn-start-${count}`))
            available.add(count)
        } catch {
          // A failed lookup cannot establish that this turn is rewindable.
        }
      }
    }),
  )
  return available
}

/** Refresh checkpoint availability for each capable daemon connection. */
export function watchRewindableTurns(
  client: WakuClient,
  cwd: string,
  taskId: string,
  turnCounts: readonly number[],
  publish: (turns: ReadonlySet<number> | null) => void,
): () => void {
  let generation = 0
  let disposed = false
  const unsubscribe = client.subscribeConnectionState(() => {
    const current = ++generation
    publish(null)
    if (!client.connected || !client.checkedRewindAvailable) return
    void rewindableTurns(client, cwd, taskId, turnCounts)
      .then((turns) => {
        if (!disposed && current === generation && client.connected && client.checkedRewindAvailable)
          publish(turns)
      })
      .catch(() => {})
  })
  return () => {
    disposed = true
    generation++
    unsubscribe()
  }
}

/** Recheck the task and checkpoint without changing files or provider history. */
export async function inspectMessageRewind(client: WakuClient, target: RewindTarget) {
  const [loaded, catalog] = await Promise.all([
    client.request({ type: 'hydrateSession', sessionId: target.taskId }),
    client.request({ type: 'loadTaskState' }),
  ])
  if (
    loaded.type !== 'session' ||
    !loaded.session ||
    loaded.session.id !== target.taskId ||
    catalog.type !== 'taskState'
  )
    throw new Error('Could not load the task for rewind.')
  const task = loaded.session
  const listed = catalog.sessions.find((item) => item.id === target.taskId)
  const project = catalog.projects.find((item) => item.id === task.project_id)
  const cwd = rewindTaskCwd(task, project?.path)
  if (
    !listed ||
    !project ||
    cwd !== target.cwd ||
    listed.project_id !== task.project_id ||
    rewindTaskCwd(listed, project.path) !== cwd ||
    listed.provider !== task.provider ||
    (listed.metadata_revision ?? 0) !== (task.metadata_revision ?? 0) ||
    (task.history_generation ?? 0) !== target.historyGeneration ||
    (listed.history_generation ?? 0) !== target.historyGeneration ||
    !['idle', 'failed'].includes(task.status) ||
    !['idle', 'failed'].includes(listed.status) ||
    task.archived_at != null ||
    listed.archived_at != null ||
    !supportsConversationHistoryEditing(task.provider)
  )
    throw new Error('The task or workspace changed. Refresh before rewinding.')

  const turn = task.turns.find(
    (item) => item.id === target.turnId && item.turn_count === target.turnCount,
  )
  const index = task.messages.findIndex((message) => message.id === target.messageId)
  const message = task.messages[index]
  if (
    !turn ||
    turn.status === 'running' ||
    !Number.isSafeInteger(turn.turn_count) ||
    turn.turn_count < 1 ||
    !message ||
    message.hidden ||
    message.role !== 'user' ||
    message.turn_id !== turn.id ||
    !opensTurn(task, index)
  )
    throw new Error('The selected message is no longer a rewind boundary.')
  if (
    task.turns.some((item) => item.turn_count >= turn.turn_count && item.provider_turn_started) &&
    !task.provider_cursor
  )
    throw new Error('The provider conversation is unavailable.')

  const startRef = `refs/waku/session-${task.id}-turn-start-${turn.turn_count}`
  const previousRef = `refs/waku/session-${task.id}-turn-${turn.turn_count - 1}`
  const restoreRef = (await hasRef(client, cwd, startRef)) ? startRef : previousRef
  if (restoreRef === previousRef && !(await hasRef(client, cwd, previousRef)))
    throw new Error('The checkpoint before this message is unavailable.')
  return { task, message, turn, cwd, restoreRef }
}

function opensTurn(task: AgentSession, index: number): boolean {
  const turnId = task.messages[index]?.turn_id
  for (let previous = index - 1; previous >= 0; previous--) {
    const message = task.messages[previous]!
    if (message.turn_id !== turnId) break
    if (message.role === 'user') return false
  }
  return true
}

async function hasRef(client: WakuClient, cwd: string, gitRef: string): Promise<boolean> {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'hasRef', cwd, git_ref: gitRef },
  })
  if (response.type !== 'workspace' || response.result.type !== 'bool')
    throw new Error('Could not check the rewind checkpoint.')
  return response.result.value
}
