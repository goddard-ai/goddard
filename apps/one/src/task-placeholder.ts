import type { AgentSession } from '@waku/client'
import type { SavedTranscript } from './transcript-data'

export function taskMarkDelay(started: number, now: number) {
  return Math.max(0, 1000 - Math.max(0, now - started))
}

// An empty page or a provider turn waiting for its first text is not an
// empty task. The catalog can also be missing detail until hydration.
export function emptyTaskGreeting(
  task: Pick<AgentSession, 'id' | 'boss_managed' | 'status'>,
  data: SavedTranscript,
  live?: AgentSession,
) {
  if (task.boss_managed || task.status !== 'idle') return false
  if (
    live &&
    (live.id !== task.id || live.turns.length || live.messages.length || live.status !== 'idle')
  )
    return false
  if (data.kind === 'legacy') {
    const session = data.session
    return (
      session.id === task.id &&
      session.detail_loaded !== false &&
      session.status === 'idle' &&
      !session.boss_managed &&
      session.messages.length === 0 &&
      session.turns.length === 0 &&
      !session.queued_messages?.length
    )
  }
  const page = data.window
  if (
    page.sessionHeader &&
    (page.sessionHeader.boss_managed || page.sessionHeader.status !== 'idle')
  )
    return false
  return (
    page.sessionId === task.id &&
    page.messageCount === 0 &&
    page.entryCount === 0 &&
    page.entries.length === 0 &&
    page.turns.length === 0 &&
    !page.queuedMessages?.length &&
    !page.hasMoreBefore &&
    !page.hasMoreAfter
  )
}
