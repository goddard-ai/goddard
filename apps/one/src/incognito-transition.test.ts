import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { composerDraftTarget } from './composer-drafts'
import { parseIncognitoCommand, transitionIncognitoDraft } from './incognito-transition'
import { newTask } from './new-task'
import { startRemoteTask } from './remote-new-task'
import { remoteSubmission, type PendingSubmission } from './remote-submission'

async function fixture(enabled = true) {
  const writes: any[] = []
  let fail = false
  const client = {
    connected: true,
    request: async (command: any) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: enabled } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      writes.push(command)
      if (fail) throw new Error('offline')
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = { id: 'draft', incognito: false }
  const target = composerDraftTarget(task, 'project')
  store.edit(target, '/incognito hello')
  return {
    store,
    client,
    task,
    target,
    writes,
    fail: () => {
      fail = true
    },
  }
}

test('recognizes only the desktop reserved invocation and keeps its optional prompt', () => {
  expect(parseIncognitoCommand(' /incognito  ')).toEqual({ prompt: null })
  expect(parseIncognitoCommand('/incognito\n hello ')).toEqual({ prompt: 'hello' })
  expect(parseIncognitoCommand('/incognito-other')).toBeNull()
})

test.each([true, false])(
  'clears the public draft before enabling temporary chat (sync=%s)',
  async (enabled) => {
    const f = await fixture(enabled)
    const version = f.store.drafts[f.target.id]!.version
    const result = await transitionIncognitoDraft(
      f.store,
      f.client,
      f.task,
      'project',
      version,
      'hello',
      () => true,
    )
    expect(result.task.incognito).toBe(true)
    expect(f.store.drafts[result.target.id]?.draft.text).toBe('hello')
    expect(f.store.drafts[f.target.id]?.draft.text).toBe('')
    expect(f.writes.at(-1).changes[0]).toEqual({
      target: { type: 'newSession', projectId: 'project' },
      draft: null,
    })
    expect(f.writes.some((request) => JSON.stringify(request).includes('hello'))).toBe(false)
  },
)

test('failed deletion keeps the original public draft and does not enable temporary chat', async () => {
  const f = await fixture()
  f.fail()
  await expect(
    transitionIncognitoDraft(
      f.store,
      f.client,
      f.task,
      'project',
      f.store.drafts[f.target.id]!.version,
      'hello',
      () => true,
    ),
  ).rejects.toThrow()
  expect(f.store.drafts[f.target.id]?.draft.text).toBe('/incognito hello')
  expect(
    f.store.drafts[composerDraftTarget({ ...f.task, incognito: true }, 'project').id]?.draft.text,
  ).toBe('')
})

test('moving into temporary mode retains attachments and annotations without persisting them', async () => {
  const f = await fixture()
  f.store.setAttachments(f.target, [
    { path: '/file', mention: 'file', name: 'file', is_dir: false, is_image: false },
  ])
  f.store.setAnnotations(f.target, [{ id: 1, message_id: 'm', spans: [], comment: 'note' }])
  const result = await transitionIncognitoDraft(
    f.store,
    f.client,
    f.task,
    'project',
    f.store.drafts[f.target.id]!.version,
    'hello',
    () => true,
  )
  expect(f.store.drafts[result.target.id]?.draft.attachments).toHaveLength(1)
  expect(f.store.drafts[result.target.id]?.draft.annotations?.[0]?.comment).toBe('note')
  expect(f.writes.every((row) => row.changes[0].draft === null)).toBe(true)
})

test('refuses stale or occupied destination drafts without clearing either', async () => {
  const f = await fixture()
  const privateTarget = composerDraftTarget({ ...f.task, incognito: true }, 'project')
  f.store.edit(privateTarget, 'keep this')
  const version = f.store.drafts[f.target.id]!.version
  await expect(
    transitionIncognitoDraft(f.store, f.client, f.task, 'project', version, 'hello', () => true),
  ).rejects.toThrow('unsent content')
  await expect(
    transitionIncognitoDraft(
      f.store,
      f.client,
      f.task,
      'project',
      version - 1,
      'hello',
      () => true,
    ),
  ).rejects.toThrow('changed')
  expect(f.store.drafts[f.target.id]?.draft.text).toBe('/incognito hello')
  expect(f.store.drafts[privateTarget.id]?.draft.text).toBe('keep this')
  expect(f.writes).toEqual([])
})

test('a rejected ownership handoff restores the original draft', async () => {
  const f = await fixture()
  const version = f.store.drafts[f.target.id]!.version
  await expect(
    transitionIncognitoDraft(
      f.store,
      f.client,
      f.task,
      'project',
      version,
      'hello',
      () => true,
      () => false,
    ),
  ).rejects.toThrow('task changed')
  expect(f.store.drafts[f.target.id]?.draft.text).toBe('/incognito hello')
})

test('leaving temporary mode carries the unsent draft into the public project slot', async () => {
  const f = await fixture()
  f.store.clearSubmitted(f.target, f.store.drafts[f.target.id]!.version)
  await f.store.save(f.target)
  const task = { ...f.task, incognito: true }
  const target = composerDraftTarget(task, 'project')
  f.store.edit(target, 'keep this')
  f.store.setAttachments(target, [
    { path: '/file', mention: 'file', name: 'file', is_dir: false, is_image: false },
  ])
  const result = await transitionIncognitoDraft(
    f.store,
    f.client,
    task,
    'project',
    f.store.drafts[target.id]!.version,
    'keep this',
    () => true,
  )
  expect(result.task.incognito).toBe(false)
  expect(f.store.drafts[result.target.id]?.draft.text).toBe('keep this')
  expect(f.store.drafts[result.target.id]?.draft.attachments).toHaveLength(1)
  expect(f.store.drafts[target.id]?.draft.text).toBe('')
  expect(f.writes.at(-1).changes[0].draft.text).toBe('keep this')
})

test('disconnect and reconnect during deletion cannot activate temporary mode', async () => {
  let listener: ((state: 'connected' | 'disconnected') => void) | undefined
  let release!: () => void
  let started!: () => void
  const ready = new Promise<void>((resolve) => {
    started = resolve
  })
  const wait = new Promise<void>((resolve) => {
    release = resolve
  })
  const client = {
    connected: true,
    subscribeConnectionState: (next: typeof listener) => {
      listener = next
      next?.('connected')
      return () => {
        listener = undefined
      }
    },
    request: async (command: any) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      started()
      await wait
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = { id: 'draft', incognito: false }
  const target = composerDraftTarget(task, 'project')
  store.edit(target, '/incognito hello')
  let committed = false
  const pending = transitionIncognitoDraft(
    store,
    client,
    task,
    'project',
    store.drafts[target.id]!.version,
    'hello',
    () => true,
    () => {
      committed = true
      return true
    },
  )
  await ready
  listener?.('disconnected')
  listener?.('connected')
  release()
  await expect(pending).rejects.toThrow('connection changed')
  expect(committed).toBe(false)
  expect(store.drafts[target.id]?.draft.text).toBe('/incognito hello')
  expect(listener).toBeUndefined()
})

test('transition and remote first send deliver the prompt once as a temporary task', async () => {
  const calls: any[] = []
  let saved: ReturnType<typeof newTask> | undefined
  const client = {
    connected: true,
    request: async (command: any) => {
      calls.push(command)
      switch (command.type) {
        case 'getSettings':
          return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
        case 'loadComposerDrafts':
          return { type: 'composerDrafts', drafts: {} }
        case 'applyComposerDraftChanges':
          return { type: 'ack' }
        case 'loadTaskState':
          return { type: 'taskState', projects: [{ id: 'p', path: '/repo' }], sessions: [] }
        case 'saveTaskState':
          saved = command.sessions[0]
          return { type: 'taskStateSaved', sessions: [saved] }
        case 'hydrateSession':
          return { type: 'session', session: saved }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'runtime' }
        case 'workspace':
          return { type: 'workspace', result: { type: 'ack' } }
        case 'promptWithConfiguration':
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  let task = newTask('p')
  const source = composerDraftTarget(task, 'p')
  store.edit(source, '/incognito hello')
  const moved = await transitionIncognitoDraft(
    store,
    client,
    task,
    'p',
    store.drafts[source.id]!.version,
    'hello',
    () => true,
    (next) => {
      task = { ...task, incognito: next.incognito }
      return true
    },
  )
  const disk = new Map<string, string>()
  const storage = {
    getItem: (key: string) => disk.get(key) ?? null,
    setItem: (key: string, value: string) => disk.set(key, value),
    removeItem: (key: string) => disk.delete(key),
  } as unknown as Storage
  const journal = remoteSubmission(storage, 'remote', 'p', '/repo', store, undefined, task.id)
  let pending: PendingSubmission | undefined
  await startRemoteTask(
    client,
    () => true,
    task,
    '/repo',
    'hello',
    [],
    undefined,
    (ids) => {
      pending = journal.begin(ids, moved.version)
    },
  )
  await journal.finish(pending!, 'confirmed', moved.version)
  journal.release(pending!)
  expect(saved?.incognito).toBe(true)
  expect(
    calls.filter((row) => row.type === 'promptWithConfiguration').map((row) => row.prompt),
  ).toEqual(['hello'])
  expect(
    calls
      .filter((row) => row.type === 'applyComposerDraftChanges')
      .every((row) => row.changes[0].draft === null),
  ).toBe(true)
  expect(disk.size).toBe(0)
})
