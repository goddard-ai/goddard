import type { ComposerDraft, Message } from '@waku/client'

type QuotedMessage = Pick<Message, 'id' | 'role' | 'turn_id' | 'created_at'>
type Session = {
  id: string
  messages: readonly QuotedMessage[]
  turns: readonly { id: string; turn_count: number }[]
}
type Page = {
  sessionId: string
  entries: readonly { data: { kind: 'message'; message: QuotedMessage } | { kind: 'activity' } }[]
  turns: Session['turns']
}
type Source = Session | { kind: 'legacy'; session: Session } | { kind: 'window'; window: Page }

export function bossAnnotationHistory(
  sessionId: string,
  author: string | undefined,
  ...sources: (Source | null | undefined)[]
) {
  const messages = new Map<string, QuotedMessage>()
  const turns = new Map<string, number>()
  for (const input of sources) {
    if (!input) continue
    const source =
      'kind' in input ? (input.kind === 'legacy' ? input.session : input.window) : input
    if ('entries' in source) {
      if (source.sessionId !== sessionId) continue
      for (const { data } of source.entries)
        if (data.kind === 'message') messages.set(data.message.id, data.message)
    } else {
      if (source.id !== sessionId) continue
      for (const message of source.messages) messages.set(message.id, message)
    }
    for (const turn of source.turns) turns.set(turn.id, turn.turn_count)
  }

  return (draft: ComposerDraft): ComposerDraft => {
    let changed = false
    const annotations = draft.annotations?.map((item) => {
      if (item.file || item.history) return item
      const message = messages.get(item.message_id)
      if (message?.role !== 'assistant') return item
      changed = true
      const row = 'message-' + message.id
      return {
        ...item,
        history: {
          session_id: sessionId,
          author: author ?? null,
          created_at: message.created_at,
          turn: message.turn_id ? (turns.get(message.turn_id) ?? null) : null,
        },
        spans: item.spans.map((span) =>
          span.row === row
            ? { ...span, row: 'boss-history-message-' + sessionId + ':' + message.id }
            : span,
        ),
      }
    })
    return changed ? { ...draft, annotations } : draft
  }
}
