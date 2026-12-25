import type { AgentSession, MessageAttachment, WakuClient } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'

type Store = ReturnType<typeof createComposerDraftStore>
type Target = Pick<AgentSession, 'id' | 'incognito'> & { draftProjectId?: string }

/** A visit changes even if the user later returns to the same task. */
export function createAttachmentVisit() {
  let previous: { key: string; client: WakuClient | null; store: Store } | undefined
  let revision = 0
  return {
    update(key: string, client: WakuClient | null, store: Store) {
      if (!previous || previous.key !== key || previous.client !== client || previous.store !== store) {
        previous = { key, client, store }
        revision++
      }
    },
    capture() {
      const initial = revision
      return () => revision === initial
    },
  }
}

/** Stage the result only while the originating visit and connection survive. */
export async function importComposerAttachments(
  client: WakuClient,
  store: Store,
  target: Target,
  current: () => boolean,
  load: (client: WakuClient, current: () => boolean) => Promise<MessageAttachment[]>,
  onUnchangedDraft?: () => void,
) {
  const version = store.drafts[target.id]?.version
  let disconnected = false
  const unsubscribe = client.subscribeConnectionState((status) => {
    if (status !== 'connected') disconnected = true
  })
  try {
    const attachments = await load(client, () => current() && !disconnected && client.connected)
    if (!current()) return false
    if (disconnected || !client.connected) throw new Error('The daemon connection changed.')
    if (!attachments.length) return true
    const slot = store.drafts[target.id]
    const existing = slot?.draft.attachments ?? []
    const unchanged = slot?.version === version
    store.setAttachments(target, [...existing, ...attachments])
    void store.save(target).catch(() => {})
    if (unchanged) onUnchangedDraft?.()
    return true
  } finally {
    unsubscribe()
  }
}
