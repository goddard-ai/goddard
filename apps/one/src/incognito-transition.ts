import type { AgentSession, ComposerDraft, WakuClient } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'
import { composerDraftTarget, saveTaskDraft } from './composer-drafts'

export function parseIncognitoCommand(text: string): { prompt: string | null } | null {
  const match = /^\/incognito(?:\s+([\s\S]*))?$/u.exec(text.trim())
  return match ? { prompt: match[1]?.trim() || null } : null
}

type Store = ReturnType<typeof createComposerDraftStore>
type Task = Pick<AgentSession, 'id' | 'incognito'>

function replace(
  store: Store,
  target: ReturnType<typeof composerDraftTarget>,
  draft: ComposerDraft,
) {
  store.edit(target, draft.text ?? '')
  store.setAttachments(target, [...(draft.attachments ?? [])])
  store.setAnnotations(target, [...(draft.annotations ?? [])])
}

/** Move an unsent project draft across the temporary-chat boundary. */
export async function transitionIncognitoDraft(
  store: Store,
  client: WakuClient,
  task: Task,
  projectId: string,
  version: number,
  prompt: string | null,
  current: () => boolean,
  commit?: (next: Task) => boolean,
) {
  const source = composerDraftTarget(task, projectId)
  const nextTask = { ...task, incognito: !task.incognito }
  const destination = composerDraftTarget(nextTask, projectId)
  const slot = store.drafts[source.id]
  const existing = store.drafts[destination.id]?.draft
  if (
    !client.connected ||
    !current() ||
    !slot ||
    slot.version !== version ||
    !['ready', 'disabled'].includes(store.status)
  )
    throw new Error('The draft changed. Review it before changing temporary-chat mode.')
  if (existing && (existing.text || existing.attachments?.length || existing.annotations?.length))
    throw new Error('The other draft contains unsent content. Review it before changing modes.')
  let disconnected = false
  const unsubscribe =
    typeof client.subscribeConnectionState === 'function'
      ? client.subscribeConnectionState((status) => {
          if (status !== 'connected') disconnected = true
        })
      : undefined
  const valid = () => !disconnected && client.connected && current()
  if (!valid()) {
    unsubscribe?.()
    throw new Error('The draft or connection changed. Review it before trying again.')
  }
  try {
    const original = JSON.parse(JSON.stringify(slot.draft)) as ComposerDraft
    const next = { ...original, text: prompt ?? '' }
    replace(store, destination, next)
    const destinationVersion = store.drafts[destination.id]!.version
    store.clearSubmitted(source, version)
    const clearedVersion = store.drafts[source.id]!.version
    try {
      await store.save(source)
      if (!valid() || store.drafts[source.id]?.version !== clearedVersion)
        throw new Error('The draft or connection changed. Review it before trying again.')
      if (!task.incognito) {
        // Even with draft sync disabled, an older public draft can still exist.
        await saveTaskDraft(client, source, { text: '', attachments: [], annotations: [] })
        if (!valid() || store.drafts[source.id]?.version !== clearedVersion)
          throw new Error('The draft or connection changed. Review it before trying again.')
      }
      if (task.incognito) {
        await store.save(destination)
        if (!valid() || store.drafts[destination.id]?.version !== destinationVersion)
          throw new Error('The draft or connection changed. Review it before trying again.')
      }
      if (store.drafts[destination.id]?.version !== destinationVersion)
        throw new Error('The destination draft changed. Review it before trying again.')
      if (commit && !commit(nextTask))
        throw new Error('The task changed. Review the draft before continuing.')
      return { task: nextTask, target: destination, version: destinationVersion }
    } catch (cause) {
      let restored = false
      if (store.drafts[source.id]?.version === clearedVersion) {
        replace(store, source, original)
        void store.save(source).catch(() => {})
        restored = true
      }
      if (restored && store.drafts[destination.id]?.version === destinationVersion)
        store.clearSubmitted(destination, destinationVersion)
      throw cause
    }
  } finally {
    unsubscribe?.()
  }
}
