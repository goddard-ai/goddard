import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { remoteFirstTurn } from './remote-first-turn'
import { newTask, prepareNewTask } from './new-task'
import { startRemoteTask } from './remote-new-task'
import { readSaved, savedDraftKey } from './saved-drafts'

async function fixture(enabled = true) {
  const owner = JSON.stringify(['remote', crypto.randomUUID()])
  const target = { id: 'new:p', draftProjectId: 'p' }
  const task = newTask('p'),
    prepared = prepareNewTask(task, 'message')
  const ids = { taskId: task.id, turnId: prepared.turnId, messageId: prepared.messageId }
  const records = new Map<string, string>()
  const storage = {
    getItem: (k: string) => records.get(k) ?? null,
    setItem: (k: string, v: string) => records.set(k, v),
    removeItem: (k: string) => records.delete(k),
  } as unknown as Storage
  const calls: string[] = []
  const client = {
    connected: true,
    request: async ({ type }: { type: string }) => {
      calls.push(type)
      switch (type) {
        case 'getSettings':
          return { type: 'settings', settings: { composer_drafts_experiment_enabled: enabled } }
        case 'loadComposerDrafts':
          return { type: 'composerDrafts', drafts: {} }
        case 'applyComposerDraftChanges':
          return { type: 'ack' }
        case 'hydrateSession':
          return { type: 'session', session: prepared.task }
        case 'loadTaskState':
          return { type: 'taskState', projects: [{ id: 'p', path: '/repo' }], sessions: [] }
        default:
          throw new Error(type)
      }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  store.edit(target, 'message')
  const version = store.drafts[target.id]!.version
  const journal = () => remoteFirstTurn(storage, owner, 'p', '/repo', store)
  const begin = () => {
    const recovery = journal()
    const pending = recovery.begin(ids, version)
    recovery.release(pending)
    return pending
  }
  return {
    task,
    prepared,
    store,
    client,
    target,
    storage,
    owner,
    records,
    calls,
    ids,
    version,
    journal,
    begin,
  }
}
test('reopening requires a matching provider-started turn, not just a persisted first message', async () => {
  const f = await fixture()
  const record = f.begin()
  const after = f.journal()
  expect(after.read()).toEqual(record)
  expect(await after.started(record, f.client, () => true)).toBe(false)
  const turn = f.prepared.task.turns[0]!
  turn.provider_turn_started = true
  expect(await after.started(record, f.client, () => true)).toBe(true)
  turn.id = crypto.randomUUID()
  expect(await after.started(record, f.client, () => true)).toBe(false)
  expect(f.calls).not.toContain('promptWithConfiguration')
})
test('offline review restores the checkpoint with rich content when no synced slot survived restart', async () => {
  const f = await fixture(false)
  f.store.setAttachments(f.target, [
    { name: 'file', path: '/repo/file', mention: 'file', is_image: false, is_dir: false },
  ])
  f.store.setAnnotations(f.target, [
    { id: 1, message_id: f.ids.messageId, comment: 'keep', spans: [] },
  ])
  const first = f.journal()
  const pending = first.begin(f.ids, f.store.drafts[f.target.id]!.version)
  first.release(pending)
  const fresh = createComposerDraftStore(f.client)
  await fresh.load()
  const recovery = remoteFirstTurn(f.storage, f.owner, 'p', '/repo', fresh)
  await recovery.finish(pending, 'park')
  expect(readSaved(f.storage, savedDraftKey(f.owner, 'p', f.target.id))[0]?.draft).toEqual(
    pending.draft,
  )
  expect(recovery.read()).toBeNull()
  expect(f.calls).not.toContain('saveTaskState')
})
test('newer edits survive confirmation, and concurrent recovery cannot release a live submission', async () => {
  const f = await fixture()
  const first = f.journal()
  const pending = first.begin(f.ids, f.version)
  try {
    await expect(f.journal().finish(pending, 'park')).rejects.toThrow()
    expect(() => f.journal().begin(f.ids, f.version)).toThrow()
    f.store.edit(f.target, 'later')
    await first.finish(pending, 'confirmed', f.version)
    expect(first.read()).toBeNull()
    expect(f.store.drafts[f.target.id]!.draft.text).toBe('later')
  } finally {
    first.release(pending)
  }
})
test('failed checkpoint blocks activation, corrupt records block overwrite and host changes stop checks', async () => {
  const f = await fixture()
  const write = f.storage.setItem
  f.storage.setItem = () => {}
  await expect(
    startRemoteTask(
      f.client,
      () => true,
      f.task,
      '/repo',
      'message',
      [],
      undefined,
      (ids) => {
        f.journal().begin(ids, f.version)
      },
    ),
  ).rejects.toThrow()
  expect(f.calls).not.toContain('saveTaskState')
  f.storage.setItem = write
  const record = f.begin()
  let current = true
  const checking = f.journal().started(record, f.client, () => current)
  current = false
  await expect(checking).rejects.toThrow()
  expect(remoteFirstTurn(f.storage, 'other', 'p', '/repo', f.store).read()).toBeNull()
  expect(() => remoteFirstTurn(f.storage, f.owner, 'p', '/moved', f.store).read()).toThrow()
  f.records.set([...f.records.keys()][0]!, 'bad')
  expect(() => f.journal().begin(f.ids, f.version)).toThrow()
})
test('lost cleanup after parking is idempotent and keeps the recovery copy', async () => {
  const f = await fixture()
  const pending = f.begin()
  const remove = f.storage.removeItem
  f.storage.removeItem = () => {}
  await expect(f.journal().finish(pending, 'park')).rejects.toThrow()
  expect(f.journal().read()).toEqual(pending)
  f.storage.removeItem = remove
  await f.journal().finish(pending, 'park')
  expect(readSaved(f.storage, savedDraftKey(f.owner, 'p', f.target.id))).toHaveLength(1)
  expect(f.store.drafts[f.target.id]!.draft.text).toBe('')
})

test('a remounted draft follows the original send until its owner releases it', async () => {
  const f = await fixture()
  const initial = f.journal()
  const record = initial.begin(f.ids, f.version)
  const reopened = f.journal()
  const states: boolean[] = []
  const stop = reopened.observe(() => states.push(reopened.sending()))
  try {
    reopened.release(reopened.read()!)
    expect(reopened.sending()).toBe(true)
    await initial.finish(record, 'confirmed', f.version)
    expect(reopened.sending()).toBe(true)
    initial.release(record)
    expect(states).toEqual([false])
    expect(reopened.read()).toBeNull()
  } finally {
    initial.release(record)
    stop()
  }
})
