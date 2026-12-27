import {
  acceptQueuedSteerPreview,
  type AgentSession,
  type QueuedMessage,
  type ReportTrigger,
} from '@waku/client'

export type SteerLookup = (taskId: string, submissionId: string) => QueuedMessage | undefined

// Called on the reducer's private session copy. Only an acknowledgement on
// the open turn can move a queued preview into the conversation.
export function acceptLiveSteer(session: AgentSession, payload: unknown, lookup?: SteerLookup) {
  const turn = session.turns.at(-1)
  if (turn?.status !== 'running' || !payload || typeof payload !== 'object') return
  const value = payload as Record<string, unknown>
  if (typeof value.message !== 'string') return
  const hidden = value.hidden === true
  const sender = typeof value.sentByTask === 'string' ? value.sentByTask : null
  const trigger = value.reportTrigger as ReportTrigger | undefined
  if (
    trigger?.eventId &&
    session.messages.some((m) => m.report_trigger?.eventId === trigger.eventId)
  )
    return
  const submission = typeof value.submissionId === 'string' ? value.submissionId : null
  const id = submission ?? trigger?.eventId ?? crypto.randomUUID()
  const previous = session.messages.find((m) => m.id === id)
  if (previous?.turn_id != null) {
    session.queued_messages = session.queued_messages?.filter((item) => item.id !== id)
    return
  }

  // A local steer may have entered the composer after the transcript window
  // was read. Retain its original display text, atoms and attachments.
  const local = submission ? lookup?.(session.id, submission) : undefined
  if (local) {
    const queued = (session.queued_messages ?? []).filter((item) => item.id !== id)
    session.queued_messages = [...queued, local]
  }
  const accepted = acceptQueuedSteerPreview(session, id, value.message, turn.id)
  session.messages = accepted.messages
  session.queued_messages = accepted.queued_messages
  const message = session.messages.find((m) => m.id === id)!
  message.sent_by_task = sender
  message.hidden = hidden
  if (trigger?.eventId) message.report_trigger = trigger
  if (hidden) return

  for (const row of session.messages) {
    if (row.role === 'assistant' && row.turn_id === turn.id) row.streaming = false
  }
  for (const block of session.transcript_blocks) {
    if (block.turn_id !== turn.id || block.content.kind !== 'activities') continue
    for (const item of block.content.data) item.complete = true
  }
  session.last_reply_at = session.updated_at
  if (!sender && !session.work_activity?.land_conflict) {
    session.work_activity = {
      at: Math.max(Date.now(), (session.work_activity?.at ?? 0) + 1),
      landed: false,
      land_conflict: null,
    }
  }
}
