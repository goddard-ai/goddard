import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { snapshot } from 'onyxia/valtio'
import { createComposerDraftStore } from './composer-draft-store'
import { composerDraftTarget } from './composer-drafts'

test('private new-task drafts stay separate from saved project drafts and never write to the daemon', async () => {
  const writes: unknown[] = []
  const client = {
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts')
        return { type: 'composerDrafts', drafts: { new_sessions: { project: { text: 'public' } } } }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = { id: 'draft-id', incognito: true }
  const target = composerDraftTarget(task, 'project')
  expect(store.drafts[target.id]).toBeUndefined()
  store.edit(target, 'private text')
  await store.save(target)
  expect(writes).toEqual([])
  expect(store.drafts[target.id]?.draft.text).toBe('private text')
  expect(store.drafts['new:project']?.draft.text).toBe('public')
  expect(composerDraftTarget({ id: 'other', incognito: true }, 'project').id).not.toBe(target.id)
  expect(composerDraftTarget({ id: 'draft-id', incognito: false }, 'project').id).toBe(
    'new:project',
  )
})

test('a draft save acknowledgment does not prevent clearing an unchanged sent draft', async () => {
  let release!: () => void
  const pending = new Promise<void>((resolve) => {
    release = resolve
  })
  let saves = 0
  const client = {
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      if (++saves === 1) await pending
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = { id: 'task' }
  store.edit(task, 'sent message')
  const sentVersion = store.drafts.task!.version
  const saving = store.save(task)
  release()
  await saving
  store.clearSubmitted(task, sentVersion)
  expect(store.drafts.task!.draft.text).toBe('')
})

test('an older submission cannot clear a newer draft loaded from the daemon', async () => {
  let text = 'first'
  const client = {
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts')
        return { type: 'composerDrafts', drafts: { sessions: { task: { text } } } }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const sentVersion = store.drafts.task!.version
  text = 'newer from another client'
  await store.load()
  store.clearSubmitted({ id: 'task' }, sentVersion)
  expect(store.drafts.task!.draft.text).toBe('newer from another client')
})

test('explicitly clearing annotations preserves draft fields and rejects stale versions', async () => {
  const writes: unknown[] = []
  const client = {
    request: async (command: any) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts')
        return {
          type: 'composerDrafts',
          drafts: {
            sessions: {
              a: {
                text: 'draft',
                attachments: [{ name: 'file', path: 'file', mention: '@file', is_dir: false, is_image: false }],
                annotations: [{ id: 1, message_id: 'm', spans: [], comment: 'note' }],
              },
            },
          },
        }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  const task = { id: 'a', incognito: false }
  await store.load()
  const version = snapshot(store).drafts.a!.version
  store.edit(task, 'newer draft')
  expect(store.clearAnnotations(task, version)).toBe(false)
  expect(snapshot(store).drafts.a!.draft.annotations).toHaveLength(1)
  expect(store.clearAnnotations(task, snapshot(store).drafts.a!.version)).toBe(true)
  expect(snapshot(store).drafts.a!.draft).toEqual({
    text: 'newer draft',
    attachments: [{ name: 'file', path: 'file', mention: '@file', is_dir: false, is_image: false }],
    annotations: [],
  })
  await store.save(task)
  expect(writes).toHaveLength(1)
  expect((writes[0] as any).changes[0].draft).toEqual({
    text: 'newer draft',
    attachments: [{ name: 'file', path: 'file', mention: '@file', is_dir: false, is_image: false }],
    annotations: [],
  })
})

test('serializes writes, preserves other draft fields and keeps failed edits for retry', async () => {
  const requests: any[] = []
  const replies: Array<(value: unknown) => void> = []
  let fail = false
  const client = {
    request: (command: any) => {
      requests.push(command)
      if (command.type === 'getSettings')
        return Promise.resolve({
          type: 'settings',
          settings: { composer_drafts_experiment_enabled: true },
        })
      if (command.type === 'loadComposerDrafts')
        return Promise.resolve({
          type: 'composerDrafts',
          drafts: { sessions: { a: { text: 'old', attachments: [{ name: 'file' }] } } },
        })
      if (fail) return Promise.reject(new Error('offline'))
      return new Promise((resolve) => replies.push(resolve))
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  const task = { id: 'a', incognito: false }
  await store.load()
  store.edit(task, 'first')
  const first = store.save(task)
  store.edit(task, 'second')
  expect(store.save(task)).toBe(first)
  expect(requests.at(-1).changes[0].draft).toEqual({
    text: 'first',
    attachments: [{ name: 'file' }],
  })
  replies.shift()!({ type: 'ack' })
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(requests.at(-1).changes[0].draft.text).toBe('second')
  replies.shift()!({ type: 'ack' })
  await first
  expect(snapshot(store).drafts.a?.dirty).toBe(false)
  store.edit(task, 'unsaved')
  fail = true
  await expect(store.save(task)).rejects.toThrow('offline')
  expect(snapshot(store).drafts.a).toMatchObject({
    draft: { text: 'unsaved' },
    dirty: true,
    error: 'offline',
  })
  fail = false
  const retry = store.save(task)
  replies.shift()!({ type: 'ack' })
  await retry
  expect(snapshot(store).drafts.a?.dirty).toBe(false)
})

test('a delayed reload cannot replace a newer edit or persist an incognito draft', async () => {
  let resolveReload!: (value: unknown) => void
  let reads = 0
  let writes = 0
  const client = {
    request: (command: any) => {
      if (command.type === 'getSettings')
        return Promise.resolve({
          type: 'settings',
          settings: { composer_drafts_experiment_enabled: true },
        })
      if (command.type === 'loadComposerDrafts') {
        if (++reads === 1)
          return Promise.resolve({
            type: 'composerDrafts',
            drafts: { sessions: { a: { text: 'old' } } },
          })
        return new Promise((resolve) => {
          resolveReload = resolve
        })
      }
      writes++
      return Promise.resolve({ type: 'ack' })
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  store.edit({ id: 'a' }, 'new')
  const loading = store.load()
  await Promise.resolve()
  await Promise.resolve()
  resolveReload({ type: 'composerDrafts', drafts: { sessions: { a: { text: 'old' } } } })
  await loading
  expect(snapshot(store).drafts.a?.draft.text).toBe('new')
  const writesBeforePrivate = writes
  store.edit({ id: 'private', incognito: true }, 'secret')
  await store.save({ id: 'private', incognito: true })
  expect(writes).toBe(writesBeforePrivate)
})

test('a reload started during a save does not restore the pre-save draft', async () => {
  let resolveSave!: (value: unknown) => void
  let resolveReload!: (value: unknown) => void
  let reads = 0
  const client = {
    request: (command: any) => {
      if (command.type === 'getSettings')
        return Promise.resolve({
          type: 'settings',
          settings: { composer_drafts_experiment_enabled: true },
        })
      if (command.type === 'loadComposerDrafts') {
        if (++reads === 1)
          return Promise.resolve({
            type: 'composerDrafts',
            drafts: { sessions: { a: { text: 'old' } } },
          })
        return new Promise((resolve) => {
          resolveReload = resolve
        })
      }
      return new Promise((resolve) => {
        resolveSave = resolve
      })
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  store.edit({ id: 'a' }, 'new')
  const saving = store.save({ id: 'a' })
  const loading = store.load()
  await Promise.resolve()
  await Promise.resolve()
  resolveSave({ type: 'ack' })
  await saving
  resolveReload({ type: 'composerDrafts', drafts: { sessions: { a: { text: 'old' } } } })
  await loading
  expect(snapshot(store).drafts.a).toMatchObject({ draft: { text: 'new' }, dirty: false })
})

test('reconnect keeps a pending edit and retries it on the new connection', async () => {
  let rejectSave!: (error: Error) => void
  const oldClient = {
    request: (command: any) => {
      if (command.type === 'getSettings')
        return Promise.resolve({
          type: 'settings',
          settings: { composer_drafts_experiment_enabled: true },
        })
      if (command.type === 'loadComposerDrafts')
        return Promise.resolve({ type: 'composerDrafts', drafts: { sessions: {} } })
      return new Promise((_, reject) => {
        rejectSave = reject
      })
    },
  } as unknown as WakuClient
  const writes: any[] = []
  const newClient = {
    request: async (command: any) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts')
        return { type: 'composerDrafts', drafts: { sessions: {} } }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(oldClient)
  await store.load()
  store.edit({ id: 'a' }, 'keep this')
  const pending = store.save({ id: 'a' })
  store.setClient(null)
  store.setClient(newClient)
  await store.load()
  rejectSave(new Error('disconnected'))
  await expect(pending).rejects.toThrow('disconnected')
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(writes[0]?.changes[0].draft.text).toBe('keep this')
  expect(snapshot(store).drafts.a?.dirty).toBe(false)
})

test('an empty edit made before the first enabled load cannot delete an unseen project draft', async () => {
  let enabled = false
  const writes: unknown[] = []
  const client = {
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: enabled } }
      if (command.type === 'loadComposerDrafts')
        return { type: 'composerDrafts', drafts: { new_sessions: { repo: { text: 'Saved' } } } }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  const target = composerDraftTarget({ id: 'draft' }, 'repo')
  await store.load()
  store.edit(target, 'Temporary')
  store.clearSubmitted(target, store.drafts[target.id]!.version)
  await store.save(target)
  enabled = true
  await store.load()
  expect(store.drafts[target.id]?.draft.text).toBe('Saved')
  expect(writes).toEqual([])

  // The saved text is now visible, so a later explicit clear must survive reconnect.
  enabled = false
  await store.load()
  store.edit(target, '')
  enabled = true
  await store.load()
  await store.save(target)
  expect(writes).toEqual([{
    type: 'applyComposerDraftChanges',
    changes: [{ target: { type: 'newSession', projectId: 'repo' }, draft: null }],
  }])
})

test('live draft settings fence stale loads and retain edits until synchronization resumes', async () => {
  const listeners = new Set<Parameters<WakuClient['subscribeSettings']>[0]>()
  const change = (enabled: boolean) => {
    for (const listener of listeners)
      listener({ composer_drafts_experiment_enabled: enabled } as Parameters<typeof listener>[0])
  }
  const writes: unknown[] = []
  let loads = 0
  const pending = Promise.withResolvers<unknown>()
  const saved = Promise.withResolvers<void>()
  const client = {
    subscribeSettings(listener: Parameters<WakuClient['subscribeSettings']>[0]) {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    async request(command: { type: string }) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') {
        if (++loads === 1) return pending.promise
        return { type: 'composerDrafts', drafts: {} }
      }
      writes.push(command)
      saved.resolve()
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  const task = { id: 'task' }
  const loading = store.load()
  await Promise.resolve()
  change(false)
  store.edit(task, 'while disabled')
  pending.resolve({ type: 'composerDrafts', drafts: {} })
  await loading
  await store.save(task)
  expect(store.status).toBe('disabled')
  expect(writes).toEqual([])
  change(true)
  await saved.promise
  await store.save(task)
  expect(writes).toEqual([{
    type: 'applyComposerDraftChanges',
    changes: [{ target: { type: 'session', sessionId: 'task' }, draft: { text: 'while disabled' } }],
  }])
  change(true)
  expect(store.status).toBe('ready')
  expect(loads).toBe(2)
  store.setClient(null)
  expect(listeners.size).toBe(0)
})

test('rewind progress belongs to its task and excludes another submission until settled', () => {
  const store = createComposerDraftStore()
  expect(store.beginSend('first', 'rewind')).toBe(true)
  expect(store.beginSend('first')).toBe(false)
  expect(store.beginSend('second')).toBe(true)
  expect(snapshot(store).sending).toEqual({ first: 'rewind', second: 'prompt' })
  store.endSend('first')
  expect(snapshot(store).sending).toEqual({ second: 'prompt' })
  expect(store.beginSend('first')).toBe(true)
  expect(store.beginSend('first', 'rewind')).toBe(false)
  expect(snapshot(store).sending.first).toBe('prompt')
})

async function bossDraftFixture(enabled = true) {
  const writes: unknown[] = []
  const client = {
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: enabled } }
      if (command.type === 'loadComposerDrafts')
        return { type: 'composerDrafts', drafts: { sessions: { old: { text: 'saved' } } } }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  return { store, writes }
}

test('Boss rotation moves unsaved text, attachments and annotations and saves only the successor', async () => {
  const { store, writes } = await bossDraftFixture()
  const old = { id: 'old' }
  store.edit(old, 'unsent')
  store.setAttachments(old, [
    { path: 'file', mention: '@file', name: 'file', is_dir: false, is_image: false },
  ])
  store.setAnnotations(old, [{ id: 1, message_id: 'message', spans: [], comment: 'check' }])
  const draft = snapshot(store).drafts.old!.draft
  const version = store.drafts.old!.version
  expect(store.rotateBossDraft('old', 'next')).toBe(true)
  await store.save({ id: 'next' })
  expect(store.drafts.old).toBeUndefined()
  expect(store.drafts.next!.draft).toEqual(draft)
  expect(store.drafts.next!.version).toBeGreaterThan(version)
  expect(writes).toEqual([
    {
      type: 'applyComposerDraftChanges',
      changes: [{ target: { type: 'session', sessionId: 'next' }, draft }],
    },
  ])
})

test('rotation survives a delayed draft reload without writing a clean draft or reviving its source', async () => {
  const { store, writes } = await bossDraftFixture()
  const loading = store.load()
  expect(store.rotateBossDraft('old', 'next')).toBe(true)
  await loading
  expect(store.drafts.old).toBeUndefined()
  expect(store.drafts.next!.draft.text).toBe('saved')
  expect(writes).toEqual([])
})

test('rotation respects newer edits, disabled persistence, clear and delivery ownership', async () => {
  const { store, writes } = await bossDraftFixture(false)
  const old = { id: 'old' }
  store.edit(old, ' /clear ')
  expect(store.rotateBossDraft('old', 'next')).toBe(false)
  store.edit(old, 'keep')
  store.beginSend('old')
  expect(store.rotateBossDraft('old', 'next')).toBe(false)
  store.endSend('old')
  store.edit({ id: 'next' }, 'newer')
  expect(store.rotateBossDraft('old', 'next')).toBe(false)
  expect(store.drafts.next!.draft.text).toBe('newer')
  expect(store.rotateBossDraft('old', 'another')).toBe(true)
  store.markUncertain('another', 'message', store.drafts.another!.version)
  expect(store.rotateBossDraft('another', 'last')).toBe(false)
  expect(store.drafts.another!.draft.text).toBe('keep')
  expect(writes).toEqual([])
})

test('quit drains the newest pending task and project drafts without persisting private edits', async () => {
  let release!: () => void
  const pending = new Promise<void>((resolve) => { release = resolve })
  const writes: unknown[] = []
  let enabled = true
  const client = {
    async request(command: { type: string; changes: unknown[] }) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: enabled } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      writes.push(...command.changes)
      if (writes.length === 1) await pending
      else if (writes.length === 2) throw new Error('project save failed')
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = { id: 'task' }
  const project = composerDraftTarget({ id: 'draft' }, 'project')
  store.edit(task, 'initial')
  const saving = store.save(task)
  store.edit(task, 'final')
  store.edit(project, 'project draft')
  store.edit({ id: 'secret', incognito: true }, 'private')
  let done = false
  const flushing = store.flushDirty().then(() => { done = true })
  await Bun.sleep(0)
  expect(done).toBeFalse()
  release()
  await Promise.all([saving, flushing])
  expect(store.drafts[project.id]?.error).toBe('project save failed')
  await store.flushDirty()
  enabled = false
  await store.load()
  store.edit(task, 'disabled')
  await store.flushDirty()
  store.setClient(null)
  await store.flushDirty()
  const session = { type: 'session', sessionId: task.id }
  const draft = { target: { type: 'newSession', projectId: 'project' }, draft: { text: 'project draft' } }
  expect(writes).toEqual([
    { target: session, draft: { text: 'initial' } },
    draft,
    { target: session, draft: { text: 'final' } },
    draft,
  ])
})

test('opening a side chat consumes only the matching command text and persists the parent extras', async () => {
  const writes: any[] = []
  const client = {
    request: async (command: any) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = { id: 'parent', incognito: false }
  const attachments = [{ name: 'file', path: 'file', mention: '@file', is_dir: false, is_image: false }]
  const annotations = [{ id: 1, message_id: 'm', spans: [], comment: 'note' }]
  store.setAttachments(task, attachments)
  store.setAnnotations(task, annotations)
  store.edit(task, '/side inspect')
  const version = store.drafts.parent!.version
  store.clearCommand(task, version)
  await store.save(task)
  expect(writes[0].changes[0].draft).toEqual({ text: '', attachments, annotations })
  store.edit(task, 'parent follow-up')
  store.clearCommand(task, version)
  expect(snapshot(store).drafts.parent!.draft).toEqual({ text: 'parent follow-up', attachments, annotations })
})

test('inline paste identities follow resident drafts only while their expanded text matches', async () => {
  const writes: unknown[] = []
  let text = 'expanded'
  const client = {
    request: async (command: { type: string }) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts')
        return { type: 'composerDrafts', drafts: { sessions: { task: { text } } } }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = { id: 'task' }
  const pastes = [{ start: 0, end: text.length, revision: 'local-only' }]
  store.edit(task, text, pastes)
  store.setAnnotations(task, [])
  await store.save(task)
  expect(JSON.stringify(writes)).toContain('expanded')
  expect(JSON.stringify(writes)).not.toContain('local-only')
  await store.load()
  expect(store.drafts.task.pastes).toEqual(pastes)
  text = 'external'
  await store.load()
  expect(store.drafts.task.pastes).toBeUndefined()
  store.edit(task, 'expanded', pastes)
  const version = store.drafts.task.version
  expect(store.rotateBossDraft('task', 'next')).toBe(true)
  store.clearSubmitted({ id: 'next' }, version)
  expect(store.drafts.next.pastes).toEqual(pastes)
  store.clearSubmitted({ id: 'next' }, store.drafts.next.version)
  expect(store.drafts.next.pastes).toBeUndefined()
})
