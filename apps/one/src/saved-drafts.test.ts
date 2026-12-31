import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { rushDraftDirectory } from './rush-drafts'
import { createComposerDraftStore } from './composer-draft-store'
import {
  forgetProjectDrafts,
  mergeLegacyDrafts,
  projectDrafts,
  workspaceDrafts,
  restoreProjectDraft,
  restoreRecentPrompt,
  draftDestinations,
  draftPreview,
  type DraftDirectory,
  changeSaved,
  undoSavedDraft,
  forgetSavedDraft,
  filterSaved,
  parkDraft,
  readSaved,
  savedDraftKey,
  useDraft,
} from './saved-drafts'

const target = { id: 'task' }
const key = savedDraftKey('local', 'project', target.id)
async function fixture(enabled = true) {
  const records = new Map<string, string>()
  const storage = {
    get length() {
      return records.size
    },
    key: (i: number) => Array.from(records.keys())[i] ?? null,
    getItem: (k: string) => records.get(k) ?? null,
    setItem: (k: string, v: string) => records.set(k, v),
  } as unknown as Storage
  const store = createComposerDraftStore({
    request: async ({ type }: { type: string }) => {
      if (type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: enabled } }
      if (type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      return { type: 'ack' }
    },
  } as unknown as WakuClient)
  await store.load()
  store.edit(target, 'first')
  return { store, storage, records }
}
test('parking saves all payloads before clearing and restores only the selected draft', async () => {
  const { storage, store } = await fixture()
  store.setAttachments(target, [
    { name: 'file', path: '/file', mention: 'file', is_dir: false, is_image: false },
  ])
  store.setAnnotations(target, [{ id: 1, message_id: 'msg', spans: [], comment: 'keep' }])
  const original = JSON.parse(JSON.stringify(store.drafts.task!.draft))
  await parkDraft(storage, key, store, target)
  expect(store.drafts.task!.draft).toEqual({ text: '', attachments: [], annotations: [] })
  store.edit(target, 'second')
  await parkDraft(storage, key, store, target)
  const rows = readSaved(storage, key)
  expect(rows.map((r) => r.draft.text)).toEqual(['second', 'first'])
  expect(readSaved(storage, savedDraftKey('remote', 'project', 'task'))).toEqual([])
  expect(await useDraft(storage, key, store, target, rows[1]!.id)).toBe(true)
  expect(store.drafts.task!.draft).toEqual(original)
  expect(readSaved(storage, key)).toEqual([rows[0]!])
})
test('failed or corrupt storage cannot clear a composer or replace saved entries', async () => {
  const { storage, store, records } = await fixture()
  records.set(key, 'bad')
  expect(() => parkDraft(storage, key, store, target)).toThrow()
  expect(records.get(key)).toBe('bad')
  records.clear()
  storage.setItem = () => {}
  expect(() => parkDraft(storage, key, store, target)).toThrow()
  expect(store.drafts.task!.draft.text).toBe('first')
})
test('incognito and sending composers cannot be parked', async () => {
  const { storage, store, records } = await fixture()
  expect(() => parkDraft(storage, key, store, { ...target, incognito: true })).toThrow()
  store.beginSend(target.id)
  expect(() => parkDraft(storage, key, store, target)).toThrow()
  expect(records.size).toBe(0)
})
test('restore refuses to overwrite live text and retains recovery copy without sync', async () => {
  const { storage, store } = await fixture(false)
  await parkDraft(storage, key, store, target)
  const id = readSaved(storage, key)[0]!.id
  store.edit(target, 'new')
  await expect(useDraft(storage, key, store, target, id)).rejects.toThrow()
  expect(store.drafts.task!.draft.text).toBe('new')
  store.edit(target, '')
  expect(await useDraft(storage, key, store, target, id)).toBe(false)
  expect(readSaved(storage, key)).toHaveLength(1)
  expect(store.drafts.task!.draft.text).toBe('first')
})

test('an edit before restore acknowledgement preserves both the edit and recovery copy', async () => {
  const { storage, store } = await fixture()
  await parkDraft(storage, key, store, target)
  const id = readSaved(storage, key)[0]!.id
  const restoring = useDraft(storage, key, store, target, id)
  store.edit(target, 'newer')
  expect(await restoring).toBe(false)
  expect(store.drafts.task!.draft.text).toBe('newer')
  expect(readSaved(storage, key)[0]?.draft.text).toBe('first')
})
test('edit and visibility preserve rich content and search by attachment name', async () => {
  const { storage, store } = await fixture()
  store.setAttachments(target, [
    { name: 'Example.md', path: '/file', mention: 'file', is_dir: false, is_image: false },
  ])
  store.setAnnotations(target, [{ id: 1, message_id: 'msg', spans: [], comment: 'keep' }])
  await parkDraft(storage, key, store, target)
  const original = readSaved(storage, key)[0]!
  const edited = changeSaved(storage, key, original, { type: 'edit', text: 'updated' })[0]!
  expect(edited.draft).toEqual({ ...original.draft, text: 'updated' })
  const hidden = changeSaved(storage, key, edited, { type: 'visibility', hidden: true })
  expect(filterSaved(hidden, false, '')).toEqual([])
  expect(filterSaved(hidden, true, 'AMPLE.MD')).toEqual(hidden)
  expect(filterSaved(hidden, true, 'UPDATED')).toEqual(hidden)
  expect(filterSaved(hidden, true, 'first')).toEqual([])
  const visible = changeSaved(storage, key, hidden[0]!, { type: 'visibility', hidden: false })
  expect(filterSaved(visible, false, '')).toEqual(visible)
  expect(() => changeSaved(storage, key, original, { type: 'delete' })).toThrow()
  expect(changeSaved(storage, key, visible[0]!, { type: 'delete' })).toEqual([])
})
test('pending restore cannot consume a concurrently edited draft', async () => {
  const { storage, store } = await fixture()
  await parkDraft(storage, key, store, target)
  const original = readSaved(storage, key)[0]!
  const restoring = useDraft(storage, key, store, target, original.id)
  changeSaved(storage, key, original, { type: 'edit', text: 'revised' })
  expect(await restoring).toBe(false)
  expect(readSaved(storage, key)[0]?.draft.text).toBe('revised')
})

test('undo use reinserts the draft at its previous position and undo park restores a rich draft', async () => {
  const { storage, store } = await fixture()
  store.setAnnotations(target, [{ id: 1, message_id: 'm', spans: [], comment: 'keep' }])
  await parkDraft(storage, key, store, target)
  store.edit(target, 'second')
  await parkDraft(storage, key, store, target)
  const rows = readSaved(storage, key)
  await useDraft(storage, key, store, target, rows[1]!.id)
  const undo = undoSavedDraft(storage, key, store, target, true)
  expect(undo?.kind).toBe('use')
  await undo!.done
  expect(readSaved(storage, key)).toEqual(rows)
  expect(store.drafts.task!.draft.text).toBe('')
  expect(await undoSavedDraft(storage, key, store, target, true)?.done).toBe(true)
  expect(store.drafts.task!.draft.text).toBe('second')
  expect(readSaved(storage, key)).toEqual([rows[1]!])
})
test('text undo wins after editing and workspace undo preserves newer content', async () => {
  const { storage, store } = await fixture()
  await parkDraft(storage, key, store, target)
  const saved = readSaved(storage, key)[0]!
  await useDraft(storage, key, store, target, saved.id)
  store.edit(target, 'later')
  expect(undoSavedDraft(storage, key, store, target, true)).toBeUndefined()
  expect(readSaved(storage, key)).toEqual([])
  await undoSavedDraft(storage, key, store, target, false)?.done
  expect(readSaved(storage, key)).toEqual([saved])
  expect(store.drafts.task!.draft.text).toBe('later')
  expect(undoSavedDraft(storage, key, store, target, false)).toBeUndefined()
  expect(readSaved(storage, key)).toHaveLength(1)
})
test('failed undo write leaves the applied payload and stack intact', async () => {
  const { storage, store } = await fixture()
  await parkDraft(storage, key, store, target)
  const saved = readSaved(storage, key)[0]!
  await useDraft(storage, key, store, target, saved.id)
  const write = storage.setItem
  storage.setItem = () => {
    throw new Error('quota')
  }
  expect(() => undoSavedDraft(storage, key, store, target, true)).toThrow('quota')
  expect(store.drafts.task!.draft.text).toBe('first')
  storage.setItem = write
  await undoSavedDraft(storage, key, store, target, true)?.done
  expect(readSaved(storage, key)).toEqual([saved])
})
test('undo never revives deleted drafts or consumes changes from a different slot', async () => {
  const { storage, store } = await fixture()
  await parkDraft(storage, key, store, target)
  const saved = readSaved(storage, key)[0]!
  expect(undoSavedDraft(storage, 'other', store, target, false)).toBeUndefined()
  changeSaved(storage, key, saved, { type: 'delete' })
  forgetSavedDraft(store, key, saved.id)
  expect(undoSavedDraft(storage, key, store, target, false)).toBeUndefined()
  expect(store.drafts.task!.draft.text).toBe('')
})

test('undo park restores annotations and keeps an offline fallback, without recursive undo', async () => {
  const { storage, store } = await fixture(false)
  const note = { id: 1, message_id: 'm', spans: [], comment: 'keep' }
  store.setAnnotations(target, [note])
  await parkDraft(storage, key, store, target)
  expect(await undoSavedDraft(storage, key, store, target, true)?.done).toBe(false)
  expect(store.drafts.task!.draft.annotations).toEqual([note])
  expect(readSaved(storage, key)).toHaveLength(1)
  expect(undoSavedDraft(storage, key, store, target, true)).toBeUndefined()
})

test('the seventeenth park evicts the oldest undo without evicting the saved draft', async () => {
  const { storage, store } = await fixture()
  for (let i = 0; i < 17; i++) {
    const slot = { id: 'slot' + i }
    store.edit(slot, 'draft' + i)
    await parkDraft(storage, slot.id, store, slot)
  }
  expect(undoSavedDraft(storage, 'slot0', store, { id: 'slot0' }, true)).toBeUndefined()
  expect(readSaved(storage, 'slot0')[0]?.draft.text).toBe('draft0')
  expect(await undoSavedDraft(storage, 'slot1', store, { id: 'slot1' }, true)?.done).toBe(true)
})

const directory: DraftDirectory = {
  name: 'Example',
  canStart: true,
  open: async () => true,
  sessions: [{ id: 'task', project_id: 'project', title: 'Previous task' }],
}
const other = savedDraftKey('local', 'project', 'other')
test('project browsing isolates hosts and projects, searches title and restores the owning slot', async () => {
  const { storage, store, records } = await fixture()
  await parkDraft(storage, key, store, target)
  records.set(savedDraftKey('remote', 'project', 'task'), 'malformed')
  records.set(savedDraftKey('local', 'project-x', 'task'), 'malformed')
  store.edit({ id: 'other' }, 'leave this alone')
  const entries = projectDrafts(storage, other)
  expect(entries.map((e) => e.slot)).toEqual(['task'])
  const resolve = draftDestinations(directory, 'project')
  expect(
    filterSaved(
      entries.map((e) => e.saved),
      false,
      'previous',
      () => resolve('task')!.label,
    ),
  ).toHaveLength(1)
  const opened: (string | null)[] = []
  expect(
    await restoreProjectDraft(
      storage,
      store,
      entries[0]!,
      {
        ...directory,
        open: async (id) => {
          opened.push(id)
          return true
        },
      },
      other,
    ),
  ).toBe(true)
  expect(opened).toEqual(['task'])
  expect(store.drafts.task!.draft.text).toBe('first')
  expect(store.drafts.other!.draft.text).toBe('leave this alone')
  expect(projectDrafts(storage, other)).toHaveLength(0)
})
test('removed local task lands in project draft and undo returns it there', async () => {
  const { storage, store } = await fixture()
  await parkDraft(storage, key, store, target)
  const entry = projectDrafts(storage, other)[0]!
  const orphan = { ...directory, sessions: [], open: async (id: string | null) => id === null }
  expect(await restoreProjectDraft(storage, store, entry, orphan, other)).toBe(true)
  const draft = { id: 'new:project', draftProjectId: 'project' }
  expect(store.drafts[draft.id]?.draft.text).toBe('first')
  await undoSavedDraft(storage, savedDraftKey('local', 'project', draft.id), store, draft, true)
    ?.done
  expect(projectDrafts(storage, key)[0]?.slot).toBe(draft.id)
})
test('failed navigation, replacement hosts and edits during opening do not consume a draft', async () => {
  const { storage, store } = await fixture()
  await parkDraft(storage, key, store, target)
  const entry = projectDrafts(storage, other)[0]!
  await expect(
    restoreProjectDraft(storage, store, entry, { ...directory, open: async () => false }, other),
  ).rejects.toThrow()
  await expect(
    restoreProjectDraft(
      storage,
      store,
      entry,
      directory,
      savedDraftKey('remote', 'project', 'task'),
    ),
  ).rejects.toThrow()
  await expect(
    restoreProjectDraft(
      storage,
      store,
      entry,
      {
        ...directory,
        open: async () => {
          store.edit(target, 'later')
          return true
        },
      },
      other,
    ),
  ).rejects.toThrow()
  expect(store.drafts.task!.draft.text).toBe('later')
  expect(projectDrafts(storage, key)).toEqual([entry])
})
test('unreadable sibling storage cannot hide healthy drafts or be overwritten by browsing', async () => {
  const { storage, store, records } = await fixture()
  await parkDraft(storage, key, store, target)
  records.set(other, 'broken')
  let failures = 0
  expect(projectDrafts(storage, key, () => failures++).map((row) => row.slot)).toEqual(['task'])
  expect(failures).toBe(1)
  expect(records.get(other)).toBe('broken')
})

test('restoring a recent prompt keeps its files and can undo to the previous draft', async () => {
  const { storage, store } = await fixture()
  const file = { name: 'file', path: '/file', mention: 'file', is_dir: false, is_image: false }
  store.setAnnotations(target, [{ id: 1, message_id: 'msg', spans: [], comment: 'keep' }])
  store.setAttachments(target, [{ ...file, name: 'original', path: '/original' }])
  const original = JSON.parse(JSON.stringify(store.drafts.task!.draft))
  await restoreRecentPrompt(store, key, target, { text: 'recent', attachments: [file] })
  expect(store.drafts.task!.draft).toEqual({ text: 'recent', attachments: [file], annotations: [] })
  expect(await undoSavedDraft(storage, key, store, target, true)?.done).toBe(true)
  expect(store.drafts.task!.draft).toEqual(original)
  await restoreRecentPrompt(store, key, target, { text: 'recent' })
  store.edit(target, 'edited afterward')
  expect(undoSavedDraft(storage, key, store, target, false)).toBeUndefined()
  expect(store.drafts.task!.draft.text).toBe('edited afterward')
})

test('an edited recall does not block workspace undo of an older parked draft', async () => {
  const { storage, store } = await fixture()
  await parkDraft(storage, key, store, target)
  const parked = readSaved(storage, key)[0]!
  await useDraft(storage, key, store, target, parked.id)
  await restoreRecentPrompt(store, key, target, { text: 'recent' })
  store.edit(target, 'new typing')
  expect(undoSavedDraft(storage, key, store, target, true)).toBeUndefined()
  expect(await undoSavedDraft(storage, key, store, target, false)?.done).toBe(true)
  expect(readSaved(storage, key)).toEqual([parked])
  expect(store.drafts.task!.draft.text).toBe('new typing')
})

test('project removal consumes imported drafts only for the chosen owner and project', async () => {
  const { storage } = await fixture()
  const legacy = { id: 'legacy', created_at: 1, legacy: true, draft: { text: 'saved' } }
  const other = savedDraftKey('remote', 'project', 'task')
  const sibling = savedDraftKey('local', 'project-2', 'task')
  for (const slot of [key, other, sibling]) storage.setItem(slot, JSON.stringify([legacy]))
  forgetProjectDrafts(storage, 'local', 'project')
  expect(mergeLegacyDrafts(storage, key, [legacy])).toBe(0)
  expect(readSaved(storage, key)).toEqual([])
  expect(readSaved(storage, other)).toEqual([legacy])
  expect(readSaved(storage, sibling)).toEqual([legacy])
})

test('Rush only dismisses for a confirmed draft switch on the same owner', async () => {
  for (const outcome of ['opened', 'failed', 'closed', 'replaced']) {
    const { storage, store } = await fixture()
    await parkDraft(storage, key, store, target)
    const entry = projectDrafts(storage, other)[0]!
    const pending = { current: null as AbortController | null }
    const result = Promise.withResolvers<boolean>()
    let current = true
    let dismissals = 0
    const destinations = rushDraftDirectory(
      directory,
      async (id, signal) => {
        expect(id).toBe(target.id)
        expect(signal).toBe(pending.current?.signal)
        return result.promise
      },
      () => current,
      () => dismissals++,
      pending,
    )
    const restore = restoreProjectDraft(storage, store, entry, destinations, other)
    expect(await destinations.open('second')).toBe(false)
    if (outcome === 'closed') pending.current!.abort()
    if (outcome === 'replaced') current = false
    result.resolve(outcome !== 'failed')
    if (outcome === 'opened') {
      expect(await restore).toBe(true)
      expect(store.drafts.task?.draft.text).toBe('first')
      expect(dismissals).toBe(1)
    } else {
      await expect(restore).rejects.toThrow('Could not open')
      expect(projectDrafts(storage, other)).toEqual([entry])
      expect(dismissals).toBe(0)
    }
    expect(pending.current).toBeNull()
  }
})

test('Rush restores its own draft in place and switches an orphan to the project draft', async () => {
  for (const same of [true, false]) {
    const { storage, store } = await fixture()
    await parkDraft(storage, key, store, target)
    const entry = projectDrafts(storage, key)[0]!
    const opened: Array<string | null> = []
    let dismissals = 0
    const destinations = rushDraftDirectory(
      { ...directory, sessions: same ? directory.sessions : [] },
      async (id) => {
        opened.push(id)
        return true
      },
      () => true,
      () => dismissals++,
      { current: null },
    )
    expect(await restoreProjectDraft(storage, store, entry, destinations, same ? key : other)).toBe(
      true,
    )
    expect(opened).toEqual(same ? [] : [null])
    expect(dismissals).toBe(same ? 0 : 1)
    expect(store.drafts[same ? 'task' : 'new:project']?.draft.text).toBe('first')
  }
})

test('draft previews flatten whitespace and never split a UTF-8 character at 240 bytes', () => {
  expect(draftPreview('  one\t two\n\nthree\u3000four ')).toBe('one two three four')
  expect(draftPreview('界'.repeat(80) + '   ')).toBe('界'.repeat(80))
  expect(draftPreview('x'.repeat(239) + '界')).toBe('x'.repeat(239) + '…')
  expect(draftPreview('𐐀'.repeat(61))).toBe('𐐀'.repeat(60) + '…')
})

test('preview truncation leaves the original text searchable and editable', async () => {
  const { storage, store } = await fixture()
  const text = 'x'.repeat(241) + '\noriginal ending'
  store.edit(target, text)
  await parkDraft(storage, key, store, target)
  const [row] = readSaved(storage, key)
  expect(draftPreview(row.draft.text!)).toBe('x'.repeat(240) + '…')
  expect(filterSaved([row], false, 'ENDING')[0].draft.text).toBe(text)
  changeSaved(storage, key, row, { type: 'edit', text: row.draft.text + '!' })
  expect(readSaved(storage, key)[0].draft.text).toBe(text + '!')
})

test('new task draft labels follow the desktop language without changing the destination', () => {
  const ja = draftDestinations(directory, 'project', 'ja')('new:project')
  expect(ja?.label).toBe('Example で新しいタスク')
  expect(ja?.target.id).toBe('new:project')
  expect(draftDestinations(directory, 'project', 'zh-CN')('task')?.label).toBe('Previous task')
})

test('workspace drafts merge only cataloged owners and keep the project badge local', async () => {
  const { storage, records } = await fixture()
  const remote = JSON.stringify(['remote', 'server'])
  const keys = [
    key,
    savedDraftKey(remote, 'project', 'task'),
    savedDraftKey('local', 'second', 'task'),
  ]
  keys.forEach((k, i) =>
    records.set(
      k,
      JSON.stringify([{ id: 'same', created_at: i, draft: { text: k }, hidden: i === 1 }]),
    ),
  )
  records.set(savedDraftKey('offline', 'project', 'task'), 'unreadable')
  records.set(savedDraftKey('local', 'removed', 'task'), 'unreadable')
  const scopes = new Set([
    savedDraftKey('local', 'project', ''),
    savedDraftKey(remote, 'project', ''),
    savedDraftKey('local', 'second', ''),
  ])
  const rows = workspaceDrafts(storage, scopes)
  expect(rows.map((r) => r.key)).toEqual([...keys].reverse())
  expect(rows[1].scope).toBe(savedDraftKey(remote, 'project', ''))
  expect(rows[1].saved.hidden).toBe(true)
  expect(projectDrafts(storage, key).map((r) => r.key)).toEqual([key])
  scopes.delete(rows[1].scope)
  expect(workspaceDrafts(storage, scopes).map((r) => r.key)).toEqual([keys[2], key])
})

test('page restore must navigate even when task IDs coincide and recheck the destination', async () => {
  const { storage, store } = await fixture()
  await parkDraft(storage, key, store, target)
  const scope = savedDraftKey('local', 'project', '')
  const [entry] = workspaceDrafts(storage, new Set([scope]))
  const opened: (string | null)[] = []
  await expect(
    restoreProjectDraft(
      storage,
      store,
      entry,
      {
        ...directory,
        open: async (id) => {
          opened.push(id)
          store.edit(target, 'arrived during activation')
          return true
        },
      },
      scope,
    ),
  ).rejects.toThrow('Save the current draft first')
  expect(opened).toEqual(['task'])
  expect(readSaved(storage, key)).toEqual([entry.saved])
  expect(store.drafts.task?.draft.text).toBe('arrived during activation')
  await expect(
    restoreProjectDraft(storage, store, entry, directory, savedDraftKey('remote', 'project', '')),
  ).rejects.toThrow('destination changed')
})
