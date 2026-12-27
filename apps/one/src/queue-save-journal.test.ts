import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { createFollowUpStore } from './follow-up-store'
import { createQueueSaveJournal } from './queue-save-journal'
import { newTask } from './new-task'

test('a restart fences a saved follow-up without recording its content or clearing a newer draft', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const storage = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => storage.get(key) ?? null,
      setItem: (key: string, value: string) => storage.set(key, value),
    },
  })
  try {
    const task = { ...newTask('project'), status: 'working' as const }
    const journal = createQueueSaveJournal('test')
    let saved = ''
    const client = {
      connected: true,
      request: async (command: any) => {
        if (command.type === 'getSettings')
          return { type: 'settings', settings: { composer_drafts_experiment_enabled: false } }
        if (command.type === 'setDesktopQueuedPrompt') {
          expect(journal.read().get(task.id)?.messageId).toBe(command.queuedMessageId)
          expect([...storage.values()].join('')).not.toContain('sensitive prompt')
          saved = command.queuedMessageId
          return { type: 'ack' }
        }
        if (command.type === 'hydrateSession') return { type: 'session', session: task }
        throw new Error('Unexpected request')
      },
    } as unknown as WakuClient
    const followUps = createFollowUpStore(
      () => {},
      async () => {},
      async () => {},
      'test',
      () => {},
      journal,
    )
    followUps.setClient(client)
    await followUps.enqueue(task, 'sensitive prompt')
    const restarted = createComposerDraftStore(client, createQueueSaveJournal('test'))
    await restarted.load()
    restarted.edit(task, 'newer draft')
    expect(restarted.beginSend(task.id)).toBe(false)
    expect(restarted.uncertain[task.id]?.messageId).toBe(saved)
    await restarted.resolveUncertain(task, saved)
    expect(restarted.drafts[task.id]?.draft.text).toBe('newer draft')
    expect(journal.read().has(task.id)).toBe(false)
    followUps.setClient(null)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('unavailable recovery storage stops a queue request before dispatch', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: () => null,
      setItem: () => {
        throw new Error('storage unavailable')
      },
    },
  })
  try {
    let requests = 0
    const client = {
      connected: true,
      request: async () => {
        requests++
        return { type: 'ack' }
      },
    } as unknown as WakuClient
    const followUps = createFollowUpStore(
      () => {},
      async () => {},
      async () => {},
      'test',
      () => {},
      createQueueSaveJournal('test'),
    )
    followUps.setClient(client)
    await expect(followUps.enqueue(newTask('project'), 'prompt')).rejects.toThrow(
      'storage unavailable',
    )
    expect(requests).toBe(0)
    followUps.setClient(null)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('reconnecting the same client while a queue acknowledgement is pending retains recovery', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const values = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
    },
  })
  try {
    let acknowledge!: (value: unknown) => void
    const client = {
      connected: true,
      request: () =>
        new Promise((resolve) => {
          acknowledge = resolve
        }),
    } as unknown as WakuClient
    const journal = createQueueSaveJournal('reconnect')
    const followUps = createFollowUpStore(
      () => {},
      async () => {},
      async () => {},
      'reconnect',
      () => {},
      journal,
    )
    followUps.setClient(client)
    const task = newTask('project')
    const sending = followUps.enqueue(task, 'follow-up')
    followUps.setClient(null)
    followUps.setClient(client)
    acknowledge({ type: 'ack' })
    await expect(sending).rejects.toThrow('connection changed')
    expect(journal.read().get(task.id)?.messageId).toBeTruthy()
    followUps.setClient(null)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('recovery stays recorded until the cleared draft is saved', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const values = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
    },
  })
  try {
    let acknowledge!: (value: unknown) => void
    const client = {
      request: async (command: { type: string }) => {
        if (command.type === 'getSettings')
          return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
        if (command.type === 'loadComposerDrafts')
          return { type: 'composerDrafts', drafts: { sessions: { task: { text: 'sent' } } } }
        return await new Promise((resolve) => {
          acknowledge = resolve
        })
      },
    } as unknown as WakuClient
    const journal = createQueueSaveJournal('draft-save')
    const store = createComposerDraftStore(client, journal)
    await store.load()
    journal.begin('task', { messageId: 'message' })
    store.clearSubmitted({ id: 'task' }, store.drafts.task!.version)
    const finishing = store.finishQueueSave({ id: 'task' }, 'message')
    expect(journal.read().has('task')).toBe(true)
    acknowledge({ type: 'ack' })
    await finishing
    expect(journal.read().has('task')).toBe(false)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('temporary journal failure recovers saved identities without restarting or releasing uncertain sends', () => {
  let available = false
  const records = new Map([['task', { messageId: 'queued' }]])
  const journal = {
    read() {
      if (!available) throw new Error('storage unavailable')
      return new Map(records)
    },
    begin() {},
    attempted() { return undefined },
    remove() {},
  }
  const store = createComposerDraftStore(null, journal)
  expect(store.beginSend('other')).toBe(false)
  store.retryQueueRecovery()
  expect(store.queueRecoveryError).not.toBeNull()
  available = true
  store.retryQueueRecovery()
  expect(store.queueRecoveryError).toBeNull()
  expect(store.uncertain.task?.messageId).toBe('queued')
  expect(store.beginSend('task')).toBe(false)
  expect(store.beginSend('other')).toBe(true)
})

test('a failed post-send journal read remains fenced until the expected record returns', () => {
  let available = true
  const records = new Map<string, { messageId: string }>()
  const journal = {
    read() {
      if (!available) throw new Error('storage unavailable')
      return new Map(records)
    },
    begin() {},
    attempted() { return 'queued' },
    remove() {},
  }
  const store = createComposerDraftStore(null, journal)
  available = false
  store.notePendingQueueSave('task', 7)
  available = true
  store.retryQueueRecovery()
  expect(store.beginSend('other')).toBe(false)
  records.set('task', { messageId: 'queued' })
  store.retryQueueRecovery()
  expect(store.uncertain.task).toMatchObject({ messageId: 'queued', draftVersion: 7 })
  expect(store.beginSend('task')).toBe(false)
  expect(store.beginSend('other')).toBe(true)
})

test('a storage failure after a non-queued send does not permanently block sending', () => {
  let available = true
  const journal = {
    read() {
      if (!available) throw new Error('storage unavailable')
      return new Map()
    },
    begin() {},
    attempted() { return undefined },
    remove() {},
  }
  const store = createComposerDraftStore(null, journal)
  available = false
  store.notePendingQueueSave('task', 7)
  expect(store.beginSend('other')).toBe(false)
  available = true
  store.retryQueueRecovery()
  expect(store.queueRecoveryError).toBeNull()
  expect(store.beginSend('other')).toBe(true)
})

test('checking a receipt from another window cannot clear the current draft', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const values = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
    },
  })
  try {
    const task = newTask('project')
    const client = {
      request: async () => ({
        type: 'settings',
        settings: { composer_drafts_experiment_enabled: false },
      }),
    } as unknown as WakuClient
    const store = createComposerDraftStore(client, createQueueSaveJournal('shared'))
    await store.load()
    store.edit(task, 'other window draft')
    const other = createQueueSaveJournal('shared')
    other.begin(task.id, { messageId: 'previous' })
    expect(() => store.recordDirectPrompt(task.id, 'new')).toThrow('previous')
    store.notePendingQueueSave(task.id, store.drafts[task.id]!.version)
    expect(store.beginSend(task.id)).toBe(false)
    await store.resolveUncertain(task, 'previous')
    expect(store.drafts[task.id]?.draft.text).toBe('other window draft')
    expect(other.read().size).toBe(0)
    expect(store.beginSend(task.id)).toBe(true)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})
