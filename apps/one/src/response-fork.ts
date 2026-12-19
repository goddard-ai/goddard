import type { AgentSession, AgentTurn, ProviderKind, WakuClient } from '@waku/client'

// Mirrors ProviderKind::supports_conversation_fork until the daemon advertises capabilities.
const forkProviders = new Set<ProviderKind>([
  'amp',
  'claude',
  'codex',
  'copilot',
  'cursor',
  'deepSeek',
  'grok',
  'muse',
  'ohMyPi',
  'openCode',
  'pi',
])

/** Both turn-aware provider operations share this capability list in the daemon. */
export function supportsConversationHistoryEditing(provider: ProviderKind): boolean {
  return forkProviders.has(provider)
}

export function forkableTurns(
  task: AgentSession,
  header: AgentSession | null,
  turns: readonly AgentTurn[],
): Map<string, number> {
  const result = new Map<string, number>()
  if (
    !header ||
    header.id !== task.id ||
    task.archived_at != null ||
    (task.status !== 'idle' && task.status !== 'failed') ||
    !supportsConversationHistoryEditing(task.provider) ||
    header.provider !== task.provider ||
    !header.provider_cursor ||
    header.provider_cursor.provider !== task.provider
  )
    return result
  for (const turn of turns)
    if (
      turn.status !== 'running' &&
      turn.provider_turn_started &&
      Number.isSafeInteger(turn.turn_count) &&
      turn.turn_count > 0
    )
      result.set(turn.id, turn.turn_count)
  return result
}

/** A missing record is inconclusive: the original provider operation may still run. */
export async function findRecordedFork(client: WakuClient, sourceId: string, operationId: string) {
  if (!client.responseForkReceiptsAvailable)
    throw new Error('This daemon cannot look up fork recovery.')
  const result = await client.request({ type: 'findResponseFork', operationId }, sourceId)
  if (result.type !== 'responseForkFound') throw new Error('Could not check the fork.')
  if (!result.session) return null
  if (!result.session.id || result.session.id === sourceId)
    throw new Error('The fork identity is invalid.')
  return result.session
}

export function foundForkNotice(task: AgentSession) {
  const title = task.title && task.title !== 'New task' ? task.title : task.auto_title || 'New task'
  return `Found fork: ${title.slice(0, 160)} (${task.id.slice(0, 8)}). Open it from the task list.`
}

/** The daemon owns the provider fork, checkpoint copy and task persistence. */
export async function forkResponse(
  client: WakuClient,
  taskId: string,
  target: { turnId: string; turnCount: number; historyGeneration: number },
  current: () => boolean = () => true,
  reviewedCwd?: string,
  beforeDispatch: () => string | void = () => {},
) {
  let connectionChanged = false
  const unsubscribe = client.subscribeConnectionState((state) => {
    if (state !== 'connected') connectionChanged = true
  })
  try {
    const loaded = await client.request({ type: 'hydrateSession', sessionId: taskId })
    if (
      !current() ||
      connectionChanged ||
      loaded.type !== 'session' ||
      !loaded.session ||
      loaded.session.id !== taskId ||
      (loaded.session.history_generation ?? 0) !== target.historyGeneration ||
      forkableTurns(loaded.session, loaded.session, loaded.session.turns).get(target.turnId) !==
        target.turnCount
    )
      throw new Error('The task or response changed. Refresh before forking.')
    const tip = loaded.session.turns.at(-1)
    const cursor = loaded.session.provider_cursor
    if (client.checkedResponseForkAvailable && (!tip || !cursor || !reviewedCwd))
      throw new Error('The task history or workspace is incomplete. Refresh before forking.')
    const command = client.checkedResponseForkAvailable && tip && cursor
      ? {
          type: 'forkSessionFromResponseChecked' as const,
          turnCount: target.turnCount,
          turnId: target.turnId,
          tipTurnId: tip.id,
          historyGeneration: target.historyGeneration,
          metadataRevision: loaded.session.metadata_revision ?? 0,
          provider: loaded.session.provider,
          providerCursor: cursor,
          projectId: loaded.session.project_id,
          workspace: loaded.session.workspace ?? { kind: 'local' as const },
          cwd: reviewedCwd!,
        }
      : { type: 'forkSessionFromResponse' as const, turnCount: target.turnCount }
    const operationId = beforeDispatch()
    const identified =
      client.responseForkReceiptsAvailable &&
      command.type === 'forkSessionFromResponseChecked' &&
      operationId
        ? { ...command, operationId }
        : command
    const response = await client.request(
      identified,
      taskId,
      undefined,
      { timeoutMs: null },
    )
    if (
      response.type !== 'sessionForked' ||
      !response.session ||
      typeof response.session.id !== 'string' ||
      !response.session.id ||
      response.session.id === taskId
    )
      throw new Error('The daemon did not confirm the forked task.')
    return { session: response.session, warning: response.checkpointWarning }
  } finally {
    unsubscribe()
  }
}
