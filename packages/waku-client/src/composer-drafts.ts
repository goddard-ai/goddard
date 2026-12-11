import type { WakuClient } from './client'
import type { ComposerDraftChange, ComposerDrafts } from './generated'

/** Read the daemon's drafts after checking its composer-drafts setting. */
export async function loadComposerDrafts(client: WakuClient): Promise<ComposerDrafts> {
  const response = await client.request({ type: 'loadComposerDrafts' })
  if (response.type !== 'composerDrafts') {
    throw new Error(`Expected composerDrafts, received ${response.type}`)
  }
  return response.drafts
}

/** Write only the changed draft targets, leaving other clients' drafts alone. */
export async function applyComposerDraftChanges(client: WakuClient, changes: ComposerDraftChange[]): Promise<void> {
  if (!changes.length) return
  const response = await client.request({ type: 'applyComposerDraftChanges', changes })
  if (response.type !== 'ack') throw new Error(`Expected ack, received ${response.type}`)
}
