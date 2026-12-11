import type { Message } from '@waku/client'

// The footer for a turn can represent several assistant parts. Do not offer
// a partial answer or strip structured atoms until that copy path is ported.
export function canCopyMessage(message: Message, partial: boolean): boolean {
  return !partial && !message.atoms?.length && (message.role === 'user' ||
    (message.role === 'assistant' && !message.turn_id && !message.streaming))
}
