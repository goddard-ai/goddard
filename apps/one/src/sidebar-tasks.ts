import type { AgentSession } from '@waku/client'

/** Metadata edits do not move a task ahead of newer conversation activity. */
export function sidebarTaskTimestamp(
  session: AgentSession,
  ordering: 'last_updated' | 'last_created' = 'last_updated',
): number {
  return ordering === 'last_created'
    ? session.created_at
    : (session.last_reply_at ?? session.created_at)
}

/** Match the desktop's ordinary task visibility for locally known sessions. */
export function sidebarTaskVisible(session: AgentSession): boolean {
  const started =
    session.detail_loaded === false ||
    session.turns.length > 0 ||
    session.messages.length > 0 ||
    session.provider_cursor != null
  return (
    started &&
    session.archived_at == null &&
    session.side_chat_of == null &&
    session.planning?.finalizedAt == null
  )
}
