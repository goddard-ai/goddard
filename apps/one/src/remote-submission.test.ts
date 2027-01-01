import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { createRemoteDaemons } from './remote-daemons'
import { remoteDraftOwner, remoteMessageOwner } from './remote-draft-owner'
import type { RemoteHost } from './remote-host-records'
import { remoteSubmission } from './remote-submission'
import { newTask, prepareNewTask } from './new-task'
import { startRemoteTask } from './remote-new-task'
import { readSaved, savedDraftKey } from './saved-drafts'
import { composerDraftTarget } from './composer-drafts'
import { remoteDraftState, saveRemoteDraftState } from './remote-draft-state'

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
  const journal = () => remoteSubmission(storage, owner, 'p', '/repo', store)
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

test('private remote first-turn recovery stays in memory and keeps the draft when parked', async () => {
  const f = await fixture()
  const target = composerDraftTarget({ id: f.task.id, incognito: true }, 'p')
  f.store.edit(target, 'private message')
  const journal = () =>
    remoteSubmission(f.storage, f.owner, 'p', '/repo', f.store, undefined, f.task.id)
  const first = journal()
  const pending = first.begin(f.ids, f.store.drafts[target.id]!.version)
  first.recordWorktree(pending, '/repo-worktree')
  first.release(pending)
  expect(f.records.size).toBe(0)
  expect(journal().read()).toEqual(pending)
  expect(remoteSubmission(f.storage, f.owner, 'p', '/repo', f.store).read()).toBeNull()
  const otherStore = createComposerDraftStore(f.client)
  expect(
    remoteSubmission(f.storage, f.owner, 'p', '/repo', otherStore, undefined, f.task.id).read(),
  ).toBeNull()
  await journal().finish(pending, 'park')
  expect(f.store.drafts[target.id]?.draft.text).toBe('private message')
  expect(journal().read()).toBeNull()
  expect(f.records.size).toBe(0)
})

test('remote draft metadata survives a remount only for the same host identity and project', () => {
  const identity = {}
  const initial = remoteDraftState(identity, 'p', () => newTask('p'))
  const changed = { ...initial, incognito: true, workspace: { kind: 'local' as const } }
  saveRemoteDraftState(identity, 'p', changed)
  expect(remoteDraftState(identity, 'p', () => newTask('p'))).toBe(changed)
  expect(remoteDraftState({}, 'p', () => newTask('p')).id).not.toBe(initial.id)
  expect(remoteDraftState(identity, 'other', () => newTask('other')).id).not.toBe(initial.id)
})

test('private remote delivery requires the matching private task and clears only its unchanged draft', async () => {
  const f = await fixture()
  const target = composerDraftTarget({ id: f.task.id, incognito: true }, 'p')
  f.store.edit(target, 'private message')
  const journal = remoteSubmission(f.storage, f.owner, 'p', '/repo', f.store, undefined, f.task.id)
  const pending = journal.begin(f.ids, f.store.drafts[target.id]!.version)
  journal.release(pending)
  f.prepared.task.turns[0]!.provider_turn_started = true
  expect(await journal.checkDelivery(pending, f.client, () => true)).toBe('unknown')
  f.prepared.task.incognito = true
  expect(await journal.checkDelivery(pending, f.client, () => true)).toBe('confirmed')
  await journal.finish(pending, 'confirmed')
  expect(f.store.drafts[target.id]?.draft.text).toBe('')
  expect(f.store.drafts[f.target.id]?.draft.text).toBe('message')
  expect(f.records.size).toBe(0)
})
test('reopening requires a matching provider-started turn, not just a persisted first message', async () => {
  const f = await fixture()
  const record = f.begin()
  const after = f.journal()
  expect(after.read()).toEqual(record)
  expect(await after.checkDelivery(record, f.client, () => true)).toBe('unknown')
  const turn = f.prepared.task.turns[0]!
  turn.provider_turn_started = true
  expect(await after.checkDelivery(record, f.client, () => true)).toBe('confirmed')
  turn.id = crypto.randomUUID()
  expect(await after.checkDelivery(record, f.client, () => true)).toBe('unknown')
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
  const recovery = remoteSubmission(f.storage, f.owner, 'p', '/repo', fresh)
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
  const checking = f.journal().checkDelivery(record, f.client, () => current)
  current = false
  await expect(checking).rejects.toThrow()
  expect(remoteSubmission(f.storage, 'other', 'p', '/repo', f.store).read()).toBeNull()
  expect(() => remoteSubmission(f.storage, f.owner, 'p', '/moved', f.store).read()).toThrow()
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

async function existingTask() {
  const { remoteComposerActions } = await import('./remote-composer')
  const f = await fixture()
  const { task, storage, store, owner } = f
  store.edit(task, 'existing session')
  const version = store.drafts[task.id]!.version
  const journal = () => remoteSubmission(storage, owner, 'p', '/repo', store, task.id)
  const calls: string[] = []
  let fail = false
  let queued = 0
  const client = {
    connected: true,
    async request(
      command: { type: string; messageId?: string; turnId?: string },
      session?: string,
    ) {
      calls.push(command.type)
      switch (command.type) {
        case 'hydrateSession':
          return { type: 'session', session: task }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'runtime' }
        case 'loadTaskState':
          return { type: 'taskState', projects: [{ id: 'p', path: '/repo' }] }
        case 'workspace':
          return { type: 'workspace', result: { type: 'ack' } }
        case 'promptWithConfiguration': {
          const record = journal().read()
          expect(record).toMatchObject({
            taskId: session,
            messageId: command.messageId,
            turnId: command.turnId,
            draft: { text: 'existing session' },
          })
          if (fail) throw new Error('lost response')
          return { type: 'ack' }
        }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const queue = {
    enqueue: async () => {
      queued++
    },
  } as unknown as Parameters<typeof remoteComposerActions>[5]
  const actions = remoteComposerActions(
    client,
    () => true,
    async () => {},
    () => {},
    async () => [],
    queue,
  )
  const send = () =>
    actions.send(task, 'existing session', [], false, undefined, { journal: journal(), version })
  return {
    ...f,
    client,
    send,
    journal,
    calls,
    loseAck: () => {
      fail = true
    },
    queued: () => queued,
  }
}
test('existing task checkpoints the actual outgoing IDs and retires its copy after acknowledged sync', async () => {
  const f = await existingTask()
  await f.send()
  expect(f.calls.at(-1)).toBe('promptWithConfiguration')
  expect(f.journal().read()).toBeNull()
  expect(f.store.drafts[f.task.id]?.draft.text).toBe('')
  expect(f.store.drafts[f.target.id]?.draft.text).toBe('message')
})
test('lost reply on an existing task is recovered only in its own slot, with no replay', async () => {
  const f = await existingTask()
  f.loseAck()
  await expect(f.send()).rejects.toThrow('Check the remote task')
  const pending = f.journal().read()!
  expect(pending.taskId).toBe(f.task.id)
  expect(remoteSubmission(f.storage, f.owner, 'p', '/repo', f.store).read()).toBeNull()
  expect(
    remoteSubmission(f.storage, f.owner, 'p', '/repo', f.store, crypto.randomUUID()).read(),
  ).toBeNull()
  await expect(f.send()).rejects.toThrow()
  expect(f.calls.filter((c) => c === 'promptWithConfiguration')).toHaveLength(1)
  f.store.edit(f.task, 'newer')
  await f.journal().finish(pending, 'park')
  expect(readSaved(f.storage, savedDraftKey(f.owner, 'p', f.task.id))[0]?.draft.text).toBe(
    'existing session',
  )
  expect(f.store.drafts[f.task.id]?.draft.text).toBe('newer')
})
test('existing task recovery excludes queued sends and refuses stale or private payloads before dispatch', async () => {
  const f = await existingTask()
  f.task.status = 'working'
  await f.send()
  expect(f.queued()).toBe(1)
  f.task.status = 'idle'
  f.task.incognito = true
  await expect(f.send()).rejects.toThrow()
  f.task.incognito = false
  f.store.edit(f.task, 'different')
  await expect(f.send()).rejects.toThrow()
  expect(f.calls).not.toContain('promptWithConfiguration')
  expect(f.records.size).toBe(0)
})

test('remote checkout survives a lost task update and only the active owner can record it', async () => {
  const f = await fixture()
  const journal = f.journal()
  const pending = journal.begin(f.ids, f.version)
  expect(() => journal.recordWorktree({ ...pending }, '/other')).toThrow()
  journal.recordWorktree(pending, '/linked')
  expect(() => journal.recordWorktree(pending, '/other')).toThrow()
  journal.release(pending)
  const reopened = f.journal()
  expect(reopened.sending()).toBe(false)
  expect(reopened.read()?.worktreePath).toBe('/linked')
  await reopened.finish(reopened.read()!, 'park')
  expect(reopened.read()).toBeNull()
})

test('checking a lost checkout save distinguishes linkage from delivery without replay', async () => {
  const f = await fixture()
  const journal = f.journal()
  const pending = journal.begin(f.ids, f.version)
  journal.recordWorktree(pending, '/linked')
  journal.release(pending)
  const task = f.prepared.task
  const check = () => f.journal().checkDelivery(pending, f.client, () => true)
  task.workspace = { kind: 'newWorktree', baseBranch: null }
  expect(await check()).toBe('unlinked')
  task.workspace = {
    kind: 'worktree',
    path: '/linked',
    name: 'linked',
    branch: null,
    baseBranch: null,
  }
  expect(await check()).toBe('linked')
  task.workspace.path = '/other'
  expect(await check()).toBe('unlinked')
  task.turns[0]!.provider_turn_started = true
  expect(await check()).toBe('confirmed')
  task.project_id = 'other'
  expect(await check()).toBe('unknown')
  expect(journal.read()).toEqual(pending)
  expect(f.calls).not.toContain('workspace')
  expect(f.calls).not.toContain('saveTaskState')
  expect(f.calls).not.toContain('promptWithConfiguration')
})

test('remote Continue records only identity and preserves a later draft during recovery', async () => {
  const { storage, owner, store, ids, journal } = await fixture()
  expect(() => journal().begin(ids, 0, true)).toThrow()
  const recovery = remoteSubmission(storage, owner, 'p', '/repo', store, ids.taskId)
  const pending = recovery.begin(ids, 0, true)
  expect(recovery.read()).toMatchObject({ ...ids, continuation: true, draft: {} })
  recovery.release(pending)
  const target = { id: ids.taskId }
  store.edit(target, 'next prompt')
  await recovery.finish(pending, 'park')
  expect(store.drafts[target.id]!.draft.text).toBe('next prompt')
  expect(recovery.read()).toBeNull()
  expect(() => recovery.begin(ids, store.drafts[target.id]!.version, true)).toThrow()
})

test('remote draft recovery follows a rename but never a replacement endpoint or copied profile', async () => {
  const f = await fixture()
  const remotes = createRemoteDaemons(async () => {
    throw new Error('offline')
  })
  const host = {
    id: crypto.randomUUID(),
    name: 'first',
    transport: { kind: 'direct', address: 'fixture:789', token: 'credential-fixture' },
  } as const
  async function install(record: RemoteHost, root = '/preview') {
    const draftOwner = await remoteMessageOwner(root, record)
    remotes.setHosts([{ ...record, draftOwner }])
    const owner = remoteDraftOwner(remotes.identityFor(host.id)!)
    return remoteSubmission(f.storage, owner, 'p', '/repo', f.store)
  }
  const initial = await install(host)
  const pending = initial.begin(f.ids, f.version)
  initial.release(pending)
  expect((await install({ ...host, name: 'renamed' })).read()).toEqual(pending)
  expect((await install(host, '/copy')).read()).toBeNull()
  expect(
    (await install({ ...host, transport: { ...host.transport, token: 'changed' } })).read(),
  ).toBeNull()
  expect(
    (await install({ ...host, transport: { ...host.transport, address: 'elsewhere' } })).read(),
  ).toBeNull()
  expect(
    (await install({ ...host, transport: { kind: 'ssh', destination: 'alias' } })).read(),
  ).toBeNull()
  expect((await install(host)).read()).toEqual(pending)
  expect(JSON.stringify([...f.records])).not.toContain(host.transport.token)
  await remotes.stop()
})
