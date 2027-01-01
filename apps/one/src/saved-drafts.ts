import { desktopText, type DesktopLocale } from './desktop-language'
import type { AgentSession, ComposerDraft } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'

type Store = ReturnType<typeof createComposerDraftStore>
type Target = Parameters<Store['edit']>[0]
export type SavedDraft = {
  legacy?: boolean
  id: string
  created_at: number
  hidden?: boolean
  draft: ComposerDraft
}
const prefix = 'goddard.savedDrafts.v1.'
export type DraftDirectory = {
  name: string
  sessions: readonly Pick<
    AgentSession,
    'id' | 'project_id' | 'title' | 'auto_title' | 'incognito' | 'archived_at'
  >[]
  open: (sessionId: string | null) => Promise<boolean>
  canStart: boolean
}
export type ProjectEntry = { key: string; slot: string; saved: SavedDraft }

export function projectDrafts(storage: Storage, activeKey: string, onUnreadable?: () => void) {
  const [owner, project] = JSON.parse(activeKey.slice(prefix.length))
  return workspaceDrafts(storage, new Set([savedDraftKey(owner, project, '')]), onUnreadable)
}

// Scan storage once, regardless of project count. Only read payloads for
// owner/project pairs present in this window's catalogs.
export function workspaceDrafts(
  storage: Storage,
  scopes: ReadonlySet<string>,
  onUnreadable?: () => void,
) {
  const result: (ProjectEntry & { scope: string })[] = []
  for (let i = 0, length = storage.length; i < length; i++) {
    const key = storage.key(i)
    if (!key?.startsWith(prefix)) continue
    let parts
    try {
      parts = JSON.parse(key.slice(prefix.length))
    } catch {
      continue
    }
    if (
      !Array.isArray(parts) ||
      parts.length !== 3 ||
      !parts.every((part) => typeof part === 'string')
    )
      continue
    const [owner, project, slot] = parts
    const scope = savedDraftKey(owner, project, '')
    if (!slot || !scopes.has(scope) || key !== savedDraftKey(owner, project, slot)) continue
    try {
      for (const saved of readSaved(storage, key)) result.push({ key, slot, saved, scope })
    } catch (error) {
      if (!onUnreadable) throw error
      onUnreadable()
    }
  }
  return result.sort((a, b) => b.saved.created_at - a.saved.created_at)
}

export function draftSessionIndex(sessions: DraftDirectory['sessions']) {
  return new Map(sessions.map((task) => [task.id, task]))
}

export function draftDestinations(
  directory: DraftDirectory,
  project: string,
  locale: DesktopLocale = 'en',
  sessions = draftSessionIndex(directory.sessions),
) {
  return (slot: string) => {
    const session = sessions.get(slot)
    if (session) {
      if (session.project_id !== project || session.incognito) return null
      return {
        target: { id: slot } as Target,
        sessionId: slot,
        label: session.title.trim() || session.auto_title || directory.name,
      }
    }
    if (!directory.canStart) return null
    return {
      target: { id: 'new:' + project, draftProjectId: project } as Target,
      sessionId: null,
      label:
        slot === 'new:' + project
          ? desktopText(locale, 'drafts.new_task_in', { project: directory.name })
          : directory.name,
    }
  }
}

export async function restoreProjectDraft(
  storage: Storage,
  store: Store,
  entry: ProjectEntry,
  directory: DraftDirectory,
  activeKey: string,
) {
  const [owner, project, current] = JSON.parse(activeKey.slice(prefix.length))
  const to = draftDestinations(directory, project)(entry.slot)
  if (!to || entry.key !== savedDraftKey(owner, project, entry.slot))
    throw new Error('The draft destination changed.')
  check(store, to.target)
  if (populated(store.drafts[to.target.id]?.draft)) throw new Error('Save the current draft first.')
  if (to.target.id !== current && !(await directory.open(to.sessionId)))
    throw new Error('Could not open the original task.')
  // The destination may have been hydrated or edited during navigation.
  return useDraft(
    storage,
    entry.key,
    store,
    to.target,
    entry.saved.id,
    entry.saved,
    true,
    savedDraftKey(owner, project, to.target.id),
  )
}

export function savedDraftKey(owner: string, project: string, target: string) {
  return prefix + JSON.stringify([owner, project, target])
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
        (row.draft.attachments == null ||
          (Array.isArray(row.draft.attachments) &&
            row.draft.attachments.every(
              (attachment: { name?: unknown }) => typeof attachment?.name === 'string',
            ))) &&
        (row.draft.annotations == null || Array.isArray(row.draft.annotations)),
    )
  )
    throw new Error('Could not read saved drafts.')
  return value
}
const listeners = new Set<() => void>()
export function observeDrafts(reload: () => void) {
  listeners.add(reload)
  return () => {
    listeners.delete(reload)
  }
}
function write(
  storage: Storage,
  key: string,
  rows: (Omit<SavedDraft, 'draft'> & { draft: Store['drafts'][string]['draft'] })[],
  notify = true,
) {
  const raw = JSON.stringify(rows)
  storage.setItem(key, raw)
  if (storage.getItem(key) !== raw) throw new Error('Could not verify saved drafts.')
  if (notify) notifyDraftsChanged()
}
export function notifyDraftsChanged() {
  for (const reload of listeners) reload()
}
function consumedKey(key: string, id: string) {
  const [owner] = JSON.parse(key.slice(prefix.length))
  // A GPUI draft UUID can be present in several copies of state.json.
  // Preserve existing markers for the default profile and remote hosts.
  return owner.startsWith('["local",') || owner.startsWith('["remote-drafts",')
    ? 'goddard.consumedLegacyDraft.v2.' + JSON.stringify([owner, id])
    : 'goddard.consumedLegacyDraft.v1.' + id
}
export function mergeLegacyDrafts(storage: Storage, key: string, candidates: SavedDraft[]) {
  const existing = readSaved(storage, key)
  const known = new Set(existing.map((row) => row.id))
  const incoming = candidates.filter(
    (row) => !known.has(row.id) && storage.getItem(consumedKey(key, row.id)) === null,
  )
  if (incoming.length)
    write(
      storage,
      key,
      [...existing, ...incoming].sort((a, b) => b.created_at - a.created_at),
      false,
    )
  return incoming.length
}

export function recoverSavedDraft(storage: Storage, key: string, saved: SavedDraft) {
  const rows = readSaved(storage, key)
  const existing = rows.find((row) => row.id === saved.id)
  if (existing) {
    if (JSON.stringify(existing.draft) !== JSON.stringify(saved.draft))
      throw new Error('The recovery draft was edited.')
    return
  }
  write(storage, key, [saved, ...rows])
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
  version: number
  previousVersion?: number
} & (
  | { kind: 'park' | 'use'; saved: SavedDraft; index: number }
  | { kind: 'prompt'; previous: ComposerDraft }
)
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
      stack.filter((entry) => entry.key !== key || entry.kind === 'prompt' || entry.saved.id !== id),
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
  undoKey = key,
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
  if (recordUndo)
    remember(store, { kind: 'use', key: undoKey, saved, index, previousVersion, version })
  return true
}

export function restoreRecentPrompt(store: Store, key: string, target: Target, draft: ComposerDraft) {
  check(store, target)
  const slot = store.drafts[target.id]
  const previous: ComposerDraft = JSON.parse(JSON.stringify(slot?.draft ?? {}))
  const previousVersion = slot?.version
  replace(store, target, { text: draft.text, attachments: draft.attachments })
  remember(store, { kind: 'prompt', key, previous, previousVersion, version: store.drafts[target.id]!.version })
  return store.save(target)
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
  const slot = store.drafts[target.id]
  let index = stack.findLastIndex((item) => item.key === key)
  // Typing owns in-field undo. Outside the field, an edited recall no longer
  // owns the slot and must not hide older parked-draft recovery.
  while (!inField && stack[index]?.kind === 'prompt' && stack[index]?.version !== slot?.version) {
    stack.splice(index, 1)
    index = stack.findLastIndex((item) => item.key === key)
  }
  const entry = stack[index]
  if (!entry) return
  // Replacing a slot increments its version even when returning to the exact
  // previous payload. Only reconnect adjacent operations with no intervening edit.
  const reconnect = () => {
    const prior = stack.findLast((item) => item.key === key)
    if (prior && prior.version === entry.previousVersion)
      prior.version = store.drafts[target.id]!.version
  }
  if (inField && slot?.version !== entry.version) return
  check(store, target)
  if (entry.kind === 'prompt') {
    if (slot?.version !== entry.version) return
    stack.splice(index, 1)
    replace(store, target, entry.previous)
    reconnect()
    return { kind: entry.kind, done: store.save(target).then(() => true) }
  }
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
  if (action.type === 'delete') {
    // Mark before removing. A failed slot write leaves the existing row authoritative.
    if (row.legacy) {
      const marker = consumedKey(key, row.id)
      storage.setItem(marker, '1')
      if (storage.getItem(marker) !== '1') throw new Error('Could not record draft removal.')
    }
    rows.splice(index, 1)
  } else if (action.type === 'visibility') row.hidden = action.hidden
  else {
    row.draft.text = action.text
    if (!populated(row.draft)) throw new Error('Use Delete to remove this draft.')
  }
  write(storage, key, rows)
  return rows
}

// Rust caps only the flattened preview at 240 UTF-8 bytes. Keep the full
// original for editing, searching and restoring into the composer.
export function draftPreview(text: string) {
  let preview = ''
  let bytes = 0
  let space = false
  for (const char of text) {
    if (/\p{White_Space}/u.test(char)) {
      space = !!preview
      continue
    }
    if (space) {
      if (bytes === 240) return preview + '…'
      preview += ' '
      bytes++
      space = false
    }
    const code = char.codePointAt(0)!
    bytes += code < 128 ? 1 : code < 2048 ? 2 : code < 65536 ? 3 : 4
    if (bytes > 240) return preview + '…'
    preview += char
  }
  return preview
}

export function matchesSaved(row: SavedDraft, hidden: boolean, needle: string, context = '') {
  return (
    !!row.hidden === hidden &&
    (!needle ||
      context.toLowerCase().includes(needle) ||
      row.draft.text?.toLowerCase().includes(needle) ||
      row.draft.attachments?.some((a) => a.name.toLowerCase().includes(needle)))
  )
}
export function filterSaved(
  rows: SavedDraft[],
  hidden: boolean,
  query: string,
  context?: (row: SavedDraft) => string,
) {
  const needle = query.trim().toLowerCase()
  return rows.filter((row) => matchesSaved(row, hidden, needle, context?.(row)))
}

export function forgetProjectDrafts(storage: Storage, owner: string, projectId: string) {
  const entries = projectDrafts(storage, savedDraftKey(owner, projectId, ''))
  for (const { key, saved } of entries) changeSaved(storage, key, saved, { type: 'delete' })
}
