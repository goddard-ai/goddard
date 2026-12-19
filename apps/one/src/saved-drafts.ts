import type { ComposerDraft } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'

type Store = ReturnType<typeof createComposerDraftStore>
type Target = Parameters<Store['edit']>[0]
export type SavedDraft = { id: string; created_at: number; hidden?: boolean; draft: ComposerDraft }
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
        (row.hidden == null || typeof row.hidden === 'boolean') &&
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
type Undo = {
  key: string
  saved: SavedDraft
  index: number
  kind: 'park' | 'use'
  version: number
  previousVersion?: number
}
const histories = new WeakMap<Store, Undo[]>()
function remember(store: Store, entry: Undo) {
  const stack = histories.get(store) ?? []
  stack.push(entry)
  if (stack.length > 16) stack.shift()
  histories.set(store, stack)
}

export function forgetSavedDraft(store: Store, key: string, id: string) {
  const stack = histories.get(store)
  if (stack)
    histories.set(
      store,
      stack.filter((entry) => entry.key !== key || entry.saved.id !== id),
    )
}

export function parkDraft(storage: Storage, key: string, store: Store, target: Target) {
  check(store, target)
  const slot = store.drafts[target.id]
  if (!slot || !populated(slot.draft)) return
  const rows = readSaved(storage, key)
  const previousVersion = slot.version
  // Snapshot before clearing the reactive slot. Undo must retain the original payload.
  const saved: SavedDraft = {
    id: crypto.randomUUID(),
    created_at: Math.floor(Date.now() / 1000),
    draft: JSON.parse(JSON.stringify(slot.draft)),
  }
  write(storage, key, [saved, ...rows])
  replace(store, target, {})
  remember(store, {
    kind: 'park',
    key,
    saved,
    index: 0,
    previousVersion,
    version: store.drafts[target.id]!.version,
  })
  return store.save(target)
}

export async function useDraft(
  storage: Storage,
  key: string,
  store: Store,
  target: Target,
  id: string,
  expected?: SavedDraft,
  recordUndo = true,
) {
  check(store, target)
  if (populated(store.drafts[target.id]?.draft)) throw new Error('Save the current draft first.')
  const rows = readSaved(storage, key)
  const index = rows.findIndex((row) => row.id === id)
  const saved = rows[index]
  if (!saved || (expected && JSON.stringify(expected) !== JSON.stringify(saved)))
    throw new Error('Draft changed. Reopen drafts to refresh.')
  const previousVersion = store.drafts[target.id]?.version
  replace(store, target, saved.draft)
  const version = store.drafts[target.id]!.version
  await store.save(target)
  const slot = store.drafts[target.id]
  // Without a confirmed durable live slot, keep the parked copy for recovery.
  if (store.status !== 'ready' || slot?.version !== version || slot.dirty) return false
  const current = readSaved(storage, key).find((row) => row.id === id)
  if (!current || JSON.stringify(current) !== JSON.stringify(saved)) return false
  changeSaved(storage, key, saved, { type: 'delete' })
  if (recordUndo) remember(store, { kind: 'use', key, saved, index, previousVersion, version })
  return true
}

// Return synchronously so a key handler can leave ordinary text undo alone.
export function undoSavedDraft(
  storage: Storage,
  key: string,
  store: Store,
  target: Target,
  inField: boolean,
) {
  const stack = histories.get(store)
  if (!stack) return
  const index = stack.findLastIndex((item) => item.key === key)
  const entry = stack[index]
  if (!entry) return
  // Replacing a slot increments its version even when returning to the exact
  // previous payload. Only reconnect adjacent operations with no intervening edit.
  const reconnect = () => {
    const prior = stack.findLast((item) => item.key === key)
    if (prior && prior.version === entry.previousVersion)
      prior.version = store.drafts[target.id]!.version
  }
  const slot = store.drafts[target.id]
  if (inField && slot?.version !== entry.version) return
  check(store, target)
  const rows = readSaved(storage, key)
  const existing = rows.find((row) => row.id === entry.saved.id)
  if (entry.kind === 'park') {
    if (populated(slot?.draft)) return
    if (!existing || JSON.stringify(existing) !== JSON.stringify(entry.saved)) {
      stack.splice(index, 1)
      return
    }
    stack.splice(index, 1)
    const done = useDraft(storage, key, store, target, existing.id, existing, false)
    reconnect()
    return { kind: entry.kind, done }
  }
  if (existing) return
  rows.splice(Math.min(entry.index, rows.length), 0, entry.saved)
  // If the write fails the live slot and its undo entry remain untouched.
  write(storage, key, rows)
  stack.splice(index, 1)
  if (slot?.version === entry.version) {
    replace(store, target, {})
    reconnect()
    return { kind: entry.kind, done: store.save(target).then(() => true) }
  }
  return { kind: entry.kind, done: Promise.resolve(true) }
}

export type DraftChange =
  { type: 'edit'; text: string } | { type: 'visibility'; hidden: boolean } | { type: 'delete' }

export function changeSaved(
  storage: Storage,
  key: string,
  expected: SavedDraft,
  action: DraftChange,
) {
  const rows = readSaved(storage, key)
  const index = rows.findIndex((row) => row.id === expected.id)
  const row = rows[index]
  if (!row || JSON.stringify(row) !== JSON.stringify(expected))
    throw new Error('Draft changed. Reopen drafts to refresh.')
  if (action.type === 'delete') rows.splice(index, 1)
  else if (action.type === 'visibility') row.hidden = action.hidden
  else {
    row.draft.text = action.text
    if (!populated(row.draft)) throw new Error('Use Delete to remove this draft.')
  }
  write(storage, key, rows)
  return rows
}

export function filterSaved(rows: SavedDraft[], hidden: boolean, query: string) {
  const needle = query.trim().toLowerCase()
  return rows.filter(
    (row) =>
      !!row.hidden === hidden &&
      (!needle ||
        row.draft.text?.toLowerCase().includes(needle) ||
        row.draft.attachments?.some((a) => a.name.toLowerCase().includes(needle))),
  )
}
