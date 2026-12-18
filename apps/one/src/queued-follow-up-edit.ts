import { atomPayloadContent, type QueuedMessage } from '@waku/client'

export function canEditQueuedFollowUp(message: QueuedMessage): boolean {
  return !message.attachments?.length || message.display_content != null
}

export function queuedFollowUpEditText(message: QueuedMessage): string {
  if (!canEditQueuedFollowUp(message))
    throw new Error('This queued message cannot be safely restored to the composer.')
  return atomPayloadContent(message.display_content ?? message.content, message.atoms)
}
