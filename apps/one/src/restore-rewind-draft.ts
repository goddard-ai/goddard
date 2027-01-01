import type { AgentSession } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'
import { rewindTaskCwd } from './rewind-preflight'
import { rewindAttachmentIdentity, type PendingRewind } from './rewind-workflow'

export function rewindDraftNotice(saved: boolean) {
  return saved
    ? 'The edited message and attachments were restored to the composer.'
    : 'The edit is in the composer for this session. Keep the recovery record until it can be saved.'
}

/** Restore an edit without replacing another composer draft or clearing its recovery journal. */
export async function restoreRewindDraft(
  drafts: ReturnType<typeof createComposerDraftStore>,
  task: AgentSession,
  checkout: { projectPath: string | null | undefined; cwd: string | null; incognito: boolean },
  pending: PendingRewind,
): Promise<boolean> {
  if (pending.target.taskId !== task.id) throw new Error('The saved edit belongs to another task.')
  // A task can keep its ID when it moves. Its saved edit may refer to
  // files in the old checkout, even when it has no separate attachments.
  if (
    task.archived_at != null ||
    task.incognito ||
    checkout.incognito ||
    drafts.drafts[task.id]?.incognito ||
    checkout.cwd !== pending.target.cwd ||
    rewindTaskCwd(task, checkout.projectPath) !== checkout.cwd
  )
    throw new Error('The task or checkout changed. Copy the saved prompt to review it separately.')
  const expected = rewindAttachmentIdentity(pending.attachments)
  const existing = drafts.drafts[task.id]?.draft
  const matches =
    existing?.text === pending.prompt &&
    rewindAttachmentIdentity(existing.attachments ?? []) === expected &&
    !existing.annotations?.length
  if (
    !matches &&
    (existing?.text?.length || existing?.attachments?.length || existing?.annotations?.length)
  )
    throw new Error('Clear the composer before restoring the saved edit.')
  if (!matches) {
    drafts.edit(task, pending.prompt)
    drafts.setAttachments(task, [...pending.attachments])
  }
  await drafts.save(task)
  const current = drafts.drafts[task.id]?.draft
  if (
    current?.text !== pending.prompt ||
    rewindAttachmentIdentity(current?.attachments ?? []) !== expected ||
    current?.annotations?.length
  )
    throw new Error(
      'The composer changed while restoring the edit. Its recovery record is still available.',
    )
  if (drafts.status === 'ready' && drafts.drafts[task.id]?.dirty)
    throw new Error('The restored edit could not be saved. Its recovery record is still available.')
  return drafts.status === 'ready'
}
