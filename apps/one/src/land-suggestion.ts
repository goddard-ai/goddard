import { landingStore, type AgentSession, type WakuClient } from '@waku/client'
import { eligibleWorktree } from './git-base'
import { pendingGitOperation, watchGitOperation } from './git-operation'
import type { SavedTranscript } from './transcript-data'

export function landSuggestionsEnabled(settings: {
  action_predictions_enabled?: unknown
  disabled_suggested_actions?: unknown
}) {
  return (
    settings.action_predictions_enabled !== false &&
    !(
      Array.isArray(settings.disabled_suggested_actions) &&
      settings.disabled_suggested_actions.includes('land')
    )
  )
}

export function landCandidate(
  task: AgentSession,
  live?: AgentSession,
  saved?: SavedTranscript | null,
) {
  const workspace = eligibleWorktree(task, true)
  if (!workspace || task.planning || (task.status !== 'idle' && task.status !== 'failed'))
    return null
  if (live && (live.id !== task.id || (live.status !== 'idle' && live.status !== 'failed')))
    return null
  let turns = task.turns
  if (live) turns = live.turns
  else if (saved?.kind === 'window') {
    if (saved.window.sessionId !== task.id || saved.window.hasMoreAfter) return null
    turns = saved.window.turns
  } else if (saved?.kind === 'legacy') {
    if (saved.session.id !== task.id) return null
    turns = saved.session.turns
  }
  const turn = turns.at(-1)
  if (turn?.status !== 'completed' || turn.checkpoint?.status !== 'ready') return null
  return {
    turn: turn.id,
    operation: {
      type: 'inspectTurnLand' as const,
      session_id: task.id,
      turn_count: turn.turn_count,
      cwd: workspace.path,
      base: workspace.baseBranch ?? null,
    },
  }
}

export type LandCandidate = NonNullable<ReturnType<typeof landCandidate>>

export function watchLandSuggestion(
  client: WakuClient,
  checkout: string,
  { operation }: LandCandidate,
  publish: (current: (() => boolean) | null) => void,
) {
  const queue = landingStore(client)
  const { session_id, cwd } = operation
  let generation = 0
  function available() {
    const { job, phase } = queue.get(session_id, cwd)
    return (
      client.connected &&
      !pendingGitOperation(checkout) &&
      phase === 'known' &&
      job?.state !== 'queued' &&
      job?.state !== 'running' &&
      !(job?.result?.type === 'land' && 'conflict' in job.result.outcome)
    )
  }
  function refresh() {
    const request = ++generation
    publish(null)
    if (!available()) return
    const current = () => generation === request && available()
    void client
      .request({ type: 'workspace', operation })
      .then((reply) => {
        if (
          reply.type === 'workspace' &&
          reply.result.type === 'bool' &&
          reply.result.value &&
          current()
        )
          publish(current)
      })
      .catch(() => {
        // Older daemons may not support this optional suggestion.
      })
  }
  const unsubscribe = queue.subscribe(session_id, cwd, refresh)
  const disconnect = client.subscribeConnectionState(refresh)
  const stop = watchGitOperation(checkout, refresh)
  return () => {
    generation++
    disconnect()
    unsubscribe()
    stop()
  }
}
