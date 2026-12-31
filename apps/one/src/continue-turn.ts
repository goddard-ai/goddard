import type { SavedTranscript } from './transcript-data'
import type { AgentSession, QueuedMessage } from '@waku/client'

export const continuePrompt = 'Continue the current task if able.'

type Verdict = {
  session: string
  generation: number
  visible: readonly { id: string }[]
}

// The catalog can omit all turns and messages. Use only a tail belonging to
// this visit, retaining the catalog's workspace and provider for send checks.
function continuationHistory(
  task: AgentSession,
  live?: AgentSession,
  saved?: SavedTranscript | null,
) {
  const window = !live && saved?.kind === 'window' ? saved.window : undefined
  const detail = live ?? (saved?.kind === 'legacy' ? saved.session : window?.sessionHeader)
  if (window && (window.sessionId !== task.id || window.hasMoreAfter)) return
  if (
    detail &&
    (detail.id !== task.id ||
      detail.project_id !== task.project_id ||
      (detail.history_generation ?? 0) !== (task.history_generation ?? 0) ||
      detail.quarantined ||
      detail.archived_at != null ||
      ['connecting', 'working', 'waiting', 'background'].includes(detail.status))
  )
    return
  const turns = window?.turns ?? detail?.turns ?? task.turns
  const tip = task.turns.at(-1)
  if (tip && tip.turn_count >= (turns.at(-1)?.turn_count ?? 0) && tip.id !== turns.at(-1)?.id)
    return
  return { turns, window, detail }
}

export function userStopped(task: AgentSession, live?: AgentSession, saved?: SavedTranscript | null) {
  const turn = continuationHistory(task, live, saved)?.turns.at(-1)
  return turn?.status === 'interrupted' && turn.interruption === 'you'
}

export function continuationTarget(
  task: AgentSession,
  live?: AgentSession,
  saved?: SavedTranscript | null,
) {
  const history = continuationHistory(task, live, saved)
  if (!history) return
  const { turns, window, detail } = history
  if (!detail && !window) return task
  return {
    ...task,
    turns,
    queued_messages: window?.queuedMessages ?? detail?.queued_messages,
    messages: window
      ? window.entries.flatMap(({ data }) => (data.kind === 'message' ? [data.message] : []))
      : detail!.messages,
  }
}

function undeliveredPrompt(task: AgentSession) {
  const turn = task.turns.at(-1)
  if (
    !turn ||
    turn.provider_turn_started !== false ||
    (turn.status !== 'interrupted' && turn.status !== 'failed')
  )
    return
  const message = task.messages.find((item) => item.turn_id === turn.id && item.role === 'user')
  // A daemon-owned report cannot be replayed as a human prompt.
  if (!message || message.sent_by_task || message.report_trigger) return
  return message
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
    !turn ||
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
  if (!turn.provider_turn_started) return undeliveredPrompt(task) ? 'ready' : undefined
  const queue = (task.queued_messages ?? []).filter(composerOwned)
  if (turn.status === 'interrupted' && turn.interruption === 'you') return 'ready'
  if (queue.some(parkedContinue)) return 'queued'
  if (!queue.length) return 'ready'
}

function composerOwned(message: QueuedMessage) {
  return message.source === undefined || message.source === 'user'
}

export function parkedContinue(message: QueuedMessage) {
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
  const original = undeliveredPrompt(selected)
  const resend = undeliveredPrompt(current)
  const expected = original ? undefined : nextContinuation(selected, automatic)
  const queued = resend ? undefined : nextContinuation(current, automatic)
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
    turn.provider_turn_started !== latest.provider_turn_started ||
    original?.id !== resend?.id ||
    !!original?.hidden !== !!resend?.hidden ||
    (resend && !resend.content.trim()) ||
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
  return { queued, resend }
}
