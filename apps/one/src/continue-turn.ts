import type { AgentSession, QueuedMessage } from '@waku/client'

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
  const queue = (task.queued_messages ?? []).filter(composerOwned)
  if (turn.status === 'interrupted' && turn.interruption === 'you') return 'ready'
  if (queue.some(parkedContinue)) return 'queued'
  if (!queue.length) return 'ready'
}

function composerOwned(message: QueuedMessage) {
  return message.source === undefined || message.source === 'user'
}

function parkedContinue(message: QueuedMessage) {
  return (
    composerOwned(message) &&
    message.hidden &&
    message.content === continuePrompt &&
    !message.report_trigger &&
    !message.outcome_reminder?.length &&
    !message.attachments?.length
  )
}

// Automatic delivery respects queue order. After Stop only the explicitly
// requested nudge may pass older paused follow-ups.
export function nextContinuation(task: AgentSession, automatic: boolean) {
  const turn = task.turns.at(-1)
  const stopped = turn?.status === 'interrupted' && turn.interruption === 'you'
  if (stopped === automatic) return
  const candidate = automatic
    ? task.queued_messages?.find(composerOwned)
    : task.queued_messages?.find(parkedContinue)
  if (candidate && parkedContinue(candidate)) return candidate
}

export function checkContinuation(
  selected: AgentSession,
  current: AgentSession,
  automatic = false,
) {
  const expected = nextContinuation(selected, automatic)
  const queued = nextContinuation(current, automatic)
  const required = automatic ? 'queued' : 'ready'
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
    availability(selected, partial) !== required ||
    availability(current, partial) !== required ||
    (automatic && !expected) ||
    expected?.id !== queued?.id ||
    expected?.durable !== queued?.durable ||
    JSON.stringify(expected?.configuration) !== JSON.stringify(queued?.configuration) ||
    (queued && current.messages.some((message) => message.id === queued.id))
  )
    throw new Error('The task changed. Review the latest turn before continuing.')
  return queued
}
