import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { parkDraft, readSaved, savedDraftKey, useDraft } from './saved-drafts'

const target = { id: 'task' }
const key = savedDraftKey('local', 'project', target.id)
async function fixture(enabled = true) {
  const records = new Map<string, string>()
  const storage = {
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
