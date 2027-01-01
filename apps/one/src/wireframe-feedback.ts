import type { AgentSession, WakuClient } from '@waku/client'
import { importComposerAttachments } from './composer-attachment-import'
import { attachmentPasteBytes } from './composer-paste'
import { importPastedText } from './attachments'
import type { createComposerDraftStore } from './composer-draft-store'

type Owner = Pick<AgentSession, 'id' | 'incognito' | 'project_id' | 'planning' | 'archived_at'>

// Explicit thread staging and private drafts belong to the current visit.
// A saved note may finish against its original non-private planning task.
export function canStageWireframeFeedback(
  original: Owner,
  latest: Owner | undefined,
  active: boolean,
  focus: boolean,
) {
  return (
    !!latest &&
    latest.id === original.id &&
    latest.project_id === original.project_id &&
    latest.archived_at == null &&
    latest.planning?.planFile === original.planning?.planFile &&
    latest.planning?.finalizedAt == null &&
    Boolean(latest.incognito) === Boolean(original.incognito) &&
    (active || (!focus && !original.incognito))
  )
}

export async function stageWireframeFeedback(
  client: WakuClient,
  store: ReturnType<typeof createComposerDraftStore>,
  task: Pick<AgentSession, 'id' | 'incognito'>,
  text: string,
  current: () => boolean,
  active = true,
) {
  const payload = text.trim()
  if (!current() || !payload) throw new Error('The planning task changed.')
  const slot = store.drafts[task.id]
  const draft = slot?.draft.text ?? ''
  const pastes = slot?.pastes ?? []
  if (pastes.some(({ start, end }) => draft.slice(start, end).trim() === payload)) return

  // A saved comment can finish after navigation. GPUI puts it in a new
  // paragraph of the original draft. Active chips append at the end of the field.
  const bytes = new TextEncoder().encode(text)
  if (!active || bytes.length <= attachmentPasteBytes) {
    const separator = !draft ? '' : !active ? '\n\n' : /\s$/u.test(draft) ? '' : ' '
    const start = draft.length + separator.length
    const value = draft + separator + payload
    store.edit(task, value, [
      ...pastes,
      { start, end: value.length, revision: crypto.randomUUID(), category: 'Wireframe feedback' },
    ])
    void store.save(task).catch(() => {})
    return
  }
  const staged = await importComposerAttachments(
    client,
    store,
    task,
    current,
    async (owner, stillCurrent) => {
      const attachment = await importPastedText(owner, text, bytes, stillCurrent)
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
