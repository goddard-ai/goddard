import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { createFollowUpStore } from './follow-up-store'
import { newTask } from './new-task'
import { remoteQueueJournal } from './remote-queue-journal'
import { remoteComposerActions } from './remote-composer'

test('remote queued sends share a durable, transport-scoped recovery identity', async () => {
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
    const identity = {}
    const shared = remoteQueueJournal(identity)
    const drafts = createComposerDraftStore(null, shared.journal)
    expect(drafts.beginSend('other')).toBe(false)
    shared.setScope('transport-a')
    drafts.retryQueueRecovery()
    expect(drafts.queueRecoveryError).toBeNull()
    const task = { ...newTask('project'), status: 'working' as const }
    const client = {
      connected: true,
      request: async (command: { type: string; queuedMessageId?: string }) => {
        if (command.type === 'setDesktopQueuedPrompt') {
          expect(shared.journal.read().get(task.id)?.messageId).toBe(command.queuedMessageId)
          return { type: 'ack' }
        }
        if (command.type === 'hydrateSession') return { type: 'session', session: task }
        throw new Error('Unexpected request')
      },
    } as unknown as WakuClient
    const queue = createFollowUpStore(
      () => {},
      async () => {},
      async () => {},
      'remote',
      undefined,
      shared.journal,
    )
    queue.setClient(client)
    await queue.enqueue(task, 'private prompt')
    const recovered = remoteQueueJournal({})
    recovered.setScope('transport-a')
    const restarted = createComposerDraftStore(null, recovered.journal)
    expect(restarted.uncertain[task.id]?.messageId).toBe(
      shared.journal.read().get(task.id)?.messageId,
    )
    expect(restarted.beginSend(task.id)).toBe(false)
    expect([...values.values()].join('')).not.toContain('private prompt')
    const other = remoteQueueJournal({})
    other.setScope('transport-b')
    expect(createComposerDraftStore(null, other.journal).uncertain[task.id]).toBeUndefined()
    expect(() => shared.setScope('transport-b')).toThrow('scope changed')
    queue.setClient(null)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('an acknowledged remote follow-up retires its journal after the draft is cleared', async () => {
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
    const shared = remoteQueueJournal({})
    shared.setScope('remote-ack')
    const task = { ...newTask('project'), status: 'working' as const }
    const client = {
      connected: true,
      request: async (command: { type: string }) => {
        if (command.type === 'getSettings')
          return { type: 'settings', settings: { composer_drafts_experiment_enabled: false } }
        if (command.type === 'hydrateSession') return { type: 'session', session: task }
        if (command.type === 'setDesktopQueuedPrompt') return { type: 'ack' }
        throw new Error('Unexpected request')
      },
    } as unknown as WakuClient
    const drafts = createComposerDraftStore(client, shared.journal)
    await drafts.load()
    drafts.edit(task, 'first follow-up')
    const version = drafts.drafts[task.id]!.version
    const queue = createFollowUpStore(
      () => {},
      async () => {},
      async () => {},
      'remote',
      undefined,
      shared.journal,
    )
    queue.setClient(client)
    const actions = remoteComposerActions(
      client,
      () => true,
      async () => {},
      () => {},
      async () => [],
      queue,
    )
    const id = await actions.send(task, 'first follow-up', [], false)
    expect(id).toBeTruthy()
    expect(shared.journal.read().get(task.id)?.messageId).toBe(id)
    drafts.clearSubmitted(task, version)
    await drafts.finishQueueSave(task, id!)
    expect(shared.journal.read().has(task.id)).toBe(false)
    expect(drafts.drafts[task.id]!.draft.text).toBe('')
    expect(await actions.send(task, 'second follow-up', [], false)).toBeTruthy()
    queue.setClient(null)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})
