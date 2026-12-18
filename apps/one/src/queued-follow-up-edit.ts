import { atomPayloadContent, type AgentSession, type QueuedMessage } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'

export function canEditQueuedFollowUp(message: QueuedMessage): boolean {
  return !message.attachments?.length || message.display_content != null
}

export function queuedFollowUpEditText(message: QueuedMessage): string {
  if (!canEditQueuedFollowUp(message))
    throw new Error('This queued message cannot be safely restored to the composer.')
  return atomPayloadContent(message.display_content ?? message.content, message.atoms)
}

export async function restoreQueuedFollowUp(
  drafts: ReturnType<typeof createComposerDraftStore>,
  task: AgentSession,
  message: QueuedMessage,
  remove: () => Promise<void>,
): Promise<void> {
  if (drafts.status !== 'ready' && drafts.status !== 'disabled')
    throw new Error('Wait for composer drafts to reconnect before editing a queued message.')
  const text = queuedFollowUpEditText(message)
  const attachments = [...(message.attachments ?? [])]
  const existing = drafts.drafts[task.id]?.draft
  const matches =
    existing?.text === text &&
    JSON.stringify(existing.attachments ?? []) === JSON.stringify(attachments) &&
    !existing.annotations?.length
  if (
    !matches &&
    (existing?.text?.trim() || existing?.attachments?.length || existing?.annotations?.length)
  )
    throw new Error('Clear the composer before editing a queued message.')
  const savingEnabled = drafts.status === 'ready'
  if (!matches) {
    drafts.edit(task, text)
    if (attachments.length) drafts.setAttachments(task, attachments)
  }
  await drafts.save(task)
  const slot = drafts.drafts[task.id]
  if (
    slot?.draft.text !== text ||
    JSON.stringify(slot.draft.attachments ?? []) !== JSON.stringify(attachments) ||
    slot.draft.annotations?.length
  )
    throw new Error(
      'The composer changed while restoring the follow-up. The queued message was kept.',
    )
  if (savingEnabled && (drafts.status !== 'ready' || slot.dirty))
    throw new Error('Could not save the follow-up draft. The queued message was kept.')
  await remove()
}
