import {
  applyComposerDraftChanges,
  loadComposerDrafts,
  type AgentSession,
  type ComposerDraft,
  type WakuClient,
} from '@waku/client'

/** Keep a private new task separate from the project's persisted new-task draft. */
export function composerDraftTarget(
  task: Pick<AgentSession, 'id' | 'incognito'>,
  draftProjectId?: string,
) {
  if (!draftProjectId) return task
  return {
    id: task.incognito ? `new-private:${draftProjectId}:${task.id}` : `new:${draftProjectId}`,
    draftProjectId,
    incognito: task.incognito,
  }
}

/** A connection-scoped draft snapshot. Callers must serialize edits for a target. */
export async function loadTaskDrafts(
  client: WakuClient,
): Promise<{ enabled: false } | { enabled: true; drafts: Map<string, ComposerDraft> }> {
  const response = await client.request({ type: 'getSettings' })
  if (response.type !== 'settings') throw new Error(`Expected settings, received ${response.type}`)
  if (!response.settings.composer_drafts_experiment_enabled) return { enabled: false }
  const drafts = await loadComposerDrafts(client)
  return {
    enabled: true,
    drafts: new Map([
      ...Object.entries(drafts.sessions ?? {}),
      ...Object.entries(drafts.new_sessions ?? {}).map(
        ([id, draft]) => [`new:${id}`, draft] as const,
      ),
    ]),
  }
}

export function isEmptyComposerDraft(draft: ComposerDraft) {
  return !draft.text?.length && !draft.attachments?.length && !draft.annotations?.length
}

/** Persist a full draft after checking that draft synchronization is enabled. */
export async function saveTaskDraft(
  client: WakuClient,
  session: Pick<AgentSession, 'id' | 'incognito'> & { draftProjectId?: string },
  draft: ComposerDraft,
): Promise<void> {
  if (session.incognito) throw new Error('Incognito task drafts cannot be persisted.')
  await applyComposerDraftChanges(client, [
    {
      target: session.draftProjectId
        ? { type: 'newSession', projectId: session.draftProjectId }
        : { type: 'session', sessionId: session.id },
      draft: isEmptyComposerDraft(draft) ? null : draft,
    },
  ])
}

// Whitespace can be persisted in a draft but does not count as a prompt for Git shortcuts.
export function emptyPushDraft(draft?: {
  text?: string
  attachments?: readonly unknown[]
  annotations?: readonly unknown[]
}) {
  return !draft?.text?.trim() && !draft?.attachments?.length && !draft?.annotations?.length
}
