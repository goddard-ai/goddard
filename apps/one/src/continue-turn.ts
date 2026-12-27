import type { AgentSession } from '@waku/client'

export const continuePrompt = 'Continue the current task if able.'

type Verdict = {
  session: string
  generation: number
  visible: readonly { id: string }[]
}

export function continueState(task: AgentSession, verdict?: Verdict) {
  const partial =
    verdict?.session === task.id &&
    verdict.generation === (task.history_generation ?? 0) &&
    verdict.visible.some(({ id }) => id === 'partial' || id === 'needs-continuation')
  return availability(task, partial)
}

function availability(task: AgentSession, partial: boolean) {
  const turn = task.turns.at(-1)
  // An unconfirmed turn needs its original prompt resent, never a hidden nudge.
  if (
    !turn?.provider_turn_started ||
    task.quarantined ||
    task.archived_at != null ||
    ['connecting', 'working', 'waiting', 'background'].includes(task.status)
  )
    return
  if (
    !(partial && turn.status === 'completed') &&
    turn.status !== 'interrupted' &&
    turn.status !== 'failed'
  )
    return
  const queue = task.queued_messages ?? []
  if (queue.some((item) => item.hidden && item.content.trim() === continuePrompt)) return 'queued'
  if (queue.length && !(turn.status === 'interrupted' && turn.interruption === 'you')) return
  return 'ready'
}

export function checkContinuation(selected: AgentSession, current: AgentSession) {
  const turn = selected.turns.at(-1)
  const latest = current.turns.at(-1)
  // A partial verdict belongs to the selected turn only. Never carry it over
  // to a newer history, even when the new last turn is also complete.
  const partial = turn?.status === 'completed'
  if (
    !turn ||
    !latest ||
    selected.id !== current.id ||
    turn.id !== latest.id ||
    turn.status !== latest.status ||
    turn.interruption !== latest.interruption ||
    (selected.history_generation ?? 0) !== (current.history_generation ?? 0) ||
    availability(selected, partial) !== 'ready' ||
    availability(current, partial) !== 'ready'
  )
    throw new Error('The task changed. Review the latest turn before continuing.')
}
