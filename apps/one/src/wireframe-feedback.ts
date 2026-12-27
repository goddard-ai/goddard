import type { AgentSession, WakuClient } from '@waku/client'
import { importComposerAttachments } from './composer-attachment-import'
import { importPastedText } from './attachments'
import type { createComposerDraftStore } from './composer-draft-store'

export async function stageWireframeFeedback(
  client: WakuClient,
  store: ReturnType<typeof createComposerDraftStore>,
  task: Pick<AgentSession, 'id' | 'incognito'>,
  text: string,
  current: () => boolean,
) {
  const payload = text.trim()
  if (!current() || !payload) throw new Error('The planning task changed.')
  const staged = await importComposerAttachments(
    client,
    store,
    task,
    current,
    async (owner, active) => {
      const attachment = await importPastedText(
        owner,
        payload,
        new TextEncoder().encode(payload),
        active,
      )
      if (
        store.drafts[task.id]?.draft.attachments?.some(
          (item) =>
            item.pasted_text_preview != null && item.blob_reference === attachment.blob_reference,
        )
      )
        return []
      return [{ ...attachment, name: 'wireframe-feedback.txt' }]
    },
  )
  if (!staged) throw new Error('The planning task changed.')
}
