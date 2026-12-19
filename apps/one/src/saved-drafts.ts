import type { ComposerDraft } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'

type Store = ReturnType<typeof createComposerDraftStore>
type Target = Parameters<Store['edit']>[0]
export type SavedDraft = { id: string; created_at: number; draft: ComposerDraft }
export function savedDraftKey(owner: string, project: string, target: string) {
  return 'goddard.savedDrafts.v1.' + JSON.stringify([owner, project, target])
}
export function populated(draft?: Store['drafts'][string]['draft']) {
  return !!(draft?.text || draft?.attachments?.length || draft?.annotations?.length)
}
export function readSaved(storage: Storage, key: string): SavedDraft[] {
  const value = JSON.parse(storage.getItem(key) ?? '[]')
  if (
    !Array.isArray(value) ||
    !value.every(
      (row) =>
        typeof row?.id === 'string' &&
        populated(row.draft) &&
        (row.draft.text == null || typeof row.draft.text === 'string') &&
        (row.draft.attachments == null || Array.isArray(row.draft.attachments)) &&
        (row.draft.annotations == null || Array.isArray(row.draft.annotations)),
    )
  )
    throw new Error('Could not read saved drafts.')
  return value
}
function write(
  storage: Storage,
  key: string,
  rows: (Omit<SavedDraft, 'draft'> & { draft: Store['drafts'][string]['draft'] })[],
) {
  const raw = JSON.stringify(rows)
  storage.setItem(key, raw)
  if (storage.getItem(key) !== raw) throw new Error('Could not verify saved drafts.')
}
function replace(store: Store, target: Target, draft: ComposerDraft) {
  store.edit(target, draft.text ?? '')
  store.setAttachments(target, draft.attachments ?? [])
  store.setAnnotations(target, draft.annotations ?? [])
}
function check(store: Store, target: Target) {
  if (target.incognito || store.drafts[target.id]?.incognito)
    throw new Error('Incognito drafts cannot be saved.')
  if (
    !['ready', 'offline', 'disabled'].includes(store.status) ||
    store.sending[target.id] ||
    store.uncertain[target.id]
  )
    throw new Error('This draft is busy.')
}
export function parkDraft(storage: Storage, key: string, store: Store, target: Target) {
  check(store, target)
  const slot = store.drafts[target.id]
  if (!slot || !populated(slot.draft)) return
  const rows = readSaved(storage, key)
  write(storage, key, [
    { id: crypto.randomUUID(), created_at: Math.floor(Date.now() / 1000), draft: slot.draft },
    ...rows,
  ])
  replace(store, target, {})
  return store.save(target)
}

export async function useDraft(
  storage: Storage,
  key: string,
  store: Store,
  target: Target,
  id: string,
) {
  check(store, target)
  if (populated(store.drafts[target.id]?.draft)) throw new Error('Save the current draft first.')
  const saved = readSaved(storage, key).find((row) => row.id === id)
  if (!saved) throw new Error('Draft no longer available.')
  replace(store, target, saved.draft)
  const version = store.drafts[target.id]!.version
  await store.save(target)
  const slot = store.drafts[target.id]
  // Without a confirmed durable live slot, keep the parked copy for recovery.
  if (store.status !== 'ready' || slot?.version !== version || slot.dirty) return false
  const current = readSaved(storage, key)
  write(
    storage,
    key,
    current.filter((row) => row.id !== id),
  )
  return true
}
