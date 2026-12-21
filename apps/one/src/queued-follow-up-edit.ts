import {
  atomPayloadContent,
  attachmentPromptToken,
  type AgentSession,
  type QueuedMessage,
} from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'
import type { AnnotationSubmission } from './annotation-submission'

export function canEditQueuedFollowUp(message: QueuedMessage): boolean {
  return legacyAttachmentText(message) !== null
}

export function queuedFollowUpEditText(message: QueuedMessage): string {
  const text = legacyAttachmentText(message)
  if (text === null)
    throw new Error('This queued message cannot be safely restored to the composer.')
  return message.display_content == null && message.attachments?.length
    ? text
    : atomPayloadContent(text, message.atoms)
}

function legacyAttachmentText(message: QueuedMessage): string | null {
  // Annotation metadata is encoded in the provider prompt, but the visible
  // text alone cannot reconstruct the original annotation draft.
  if (
    message.content.startsWith('Annotation 1:\n') &&
    message.content.includes('When responding, refer to the annotations above by their label')
  )
    return null
  if (message.display_content != null) return message.display_content
  if (!message.attachments?.length) return message.content
  const suffix = message.attachments.map(attachmentPromptToken).join(' ')
  if (message.content === suffix) return ''
  if (!message.content.endsWith(` ${suffix}`)) return null
  const text = message.content.slice(0, -suffix.length - 1)
  // Sending trims the draft; only recover a suffix if re-sending preserves the prompt.
  return text && text.trim() === text ? text : null
}

export async function restoreQueuedFollowUp(
  drafts: ReturnType<typeof createComposerDraftStore>,
  task: AgentSession,
  message: QueuedMessage,
  remove: () => Promise<void>,
  annotatedDraft?: AnnotationSubmission['draft'] | null,
): Promise<void> {
  if (drafts.status !== 'ready' && drafts.status !== 'disabled')
    throw new Error('Wait for composer drafts to reconnect before editing a queued message.')
  const text = annotatedDraft ? annotatedDraft.text : queuedFollowUpEditText(message)
  const attachments = [...(message.attachments ?? [])]
  const annotations = annotatedDraft?.annotations ?? []
  const existing = drafts.drafts[task.id]?.draft
  const matches =
    existing?.text === text &&
    JSON.stringify(existing.attachments ?? []) === JSON.stringify(attachments) &&
    JSON.stringify(existing.annotations ?? []) === JSON.stringify(annotations)
  if (
    !matches &&
    (existing?.text?.trim() || existing?.attachments?.length || existing?.annotations?.length)
  )
    throw new Error('Clear the composer before editing a queued message.')
  const savingEnabled = drafts.status === 'ready' && !task.incognito
  if (!matches) {
    drafts.edit(task, text)
    if (attachments.length) drafts.setAttachments(task, attachments)
    if (annotations.length) drafts.setAnnotations(task, annotations)
  }
  await drafts.save(task)
  const slot = drafts.drafts[task.id]
  if (
    slot?.draft.text !== text ||
    JSON.stringify(slot.draft.attachments ?? []) !== JSON.stringify(attachments) ||
    JSON.stringify(slot.draft.annotations ?? []) !== JSON.stringify(annotations)
  )
    throw new Error(
      'The composer changed while restoring the follow-up. The queued message was kept.',
    )
  if (savingEnabled && (drafts.status !== 'ready' || slot.dirty))
    throw new Error('Could not save the follow-up draft. The queued message was kept.')
  await remove()
}
