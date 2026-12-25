import type { ComposerDraft } from '@waku/client'
import { validDraftPayload } from './legacy-saved-drafts'

const capacity = 5

export function recentPromptLabel(draft: ComposerDraft): string {
  const text = draft.text?.trim().replace(/\s+/gu, ' ') ||
    draft.attachments?.map((item) => item.name).join(', ') || ''
  const characters = Array.from(text)
  return characters.length > 72 ? characters.slice(0, 72).join('') + '…' : text
}

export function readRecentPrompts(storage: Storage, owner: string): ComposerDraft[] {
  const value: unknown = JSON.parse(storage.getItem('goddard.one.recent-prompts:' + owner) ?? '[]')
  if (!Array.isArray(value) || !value.every(validDraftPayload))
    throw new Error('Could not read recently sent prompts.')
  return value.slice(0, capacity).map(({ text, attachments }) => ({ text, attachments }))
}

export function recordRecentPrompt(storage: Storage, owner: string, draft: ComposerDraft): ComposerDraft[] {
  const rows = readRecentPrompts(storage, owner)
  const item = { text: draft.text, attachments: draft.attachments?.length ? draft.attachments : undefined }
  if ((!item.text?.trim() && !item.attachments?.length) ||
      JSON.stringify(rows[0]) === JSON.stringify(item)) return rows
  const next = [item, ...rows].slice(0, capacity)
  storage.setItem('goddard.one.recent-prompts:' + owner, JSON.stringify(next))
  return next
}
