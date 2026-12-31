import { expect, test } from 'bun:test'
import type { AgentSession, QueuedMessage, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { createFollowUpStore, QueuedPromptSaveUncertainError } from './follow-up-store'
import { newTask } from './new-task'

test('a lost queue acknowledgement checks the saved message without replay and preserves a newer draft', async () => {
  const task = { ...newTask('project'), status: 'working' } as AgentSession
  const requests: Array<{ queuedMessageId: string; message: QueuedMessage }> = []
  let saved: QueuedMessage | undefined
  const client = {
    connected: true,
    request: async (request: any) => {
      if (request.type === 'setDesktopQueuedPrompt') {
        requests.push(request)
        if (!saved) {
          saved = request.message
          throw new Error('acknowledgement lost')
        }
        expect(request.message).toEqual(saved)
        return { type: 'ack' }
      }
      if (request.type === 'hydrateSession')
        return { type: 'session', session: { ...task, queued_messages: saved ? [saved] : [] } }
      if (request.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: false } }
      throw new Error(`Unexpected ${request.type}`)
    },
  } as unknown as WakuClient
  const followUps = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  followUps.setClient(client)
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  drafts.edit(task, 'original')
  const version = drafts.drafts[task.id]!.version
  let uncertain: QueuedPromptSaveUncertainError | undefined
  try {
    await followUps.enqueue(task, 'original')
  } catch (error) {
    if (!(error instanceof QueuedPromptSaveUncertainError)) throw error
    uncertain = error
  }
  expect(uncertain).toBeDefined()
  drafts.markUncertain(task.id, uncertain!.queuedMessage.id, version, uncertain!.queuedMessage)
  drafts.edit(task, 'newer')
  expect(await followUps.checkUncertainSave(task.id, uncertain!.queuedMessage)).toBe(true)
  await drafts.resolveUncertain(task, uncertain!.queuedMessage.id)
  expect(requests).toHaveLength(1)
  expect(drafts.drafts[task.id]!.draft.text).toBe('newer')
  expect(drafts.uncertain[task.id]).toBeUndefined()
  followUps.setClient(null)
})

test('an old recovery result cannot resolve a later uncertain submission', async () => {
  const client = {
    request: async () => ({
      type: 'settings',
      settings: { composer_drafts_experiment_enabled: false },
    }),
  } as unknown as WakuClient
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  const task = { id: 'task' } as AgentSession
  drafts.edit(task, 'draft')
  drafts.markUncertain(task.id, 'first', 1)
  drafts.markUncertain(task.id, 'second', 1)
  await drafts.resolveUncertain(task, 'first')
  expect(drafts.uncertain[task.id]?.messageId).toBe('second')
  expect(drafts.drafts[task.id]!.draft.text).toBe('draft')
})

test('a recovered steer targets its original turn and stays queued if that turn changed', async () => {
  const originalStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const values = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
    },
  })
  try {
    for (const changed of [false, true]) {
      const task = {
        ...newTask('project'),
        status: 'working',
        turns: [{ id: 'original-turn', status: 'running', provider_turn_started: true }],
      } as AgentSession
      let saved: QueuedMessage | undefined
      let attempts = 0
      const requests: string[] = []
      const client = {
        connected: true,
        subscribe: () => () => {},
        request: async (request: any) => {
          requests.push(request.type)
          if (request.type === 'setDesktopQueuedPrompt') {
            saved = request.message
            if (++attempts === 1) throw new Error('lost ack')
            return { type: 'ack' }
          }
          if (request.type === 'hydrateSession')
            return {
              type: 'session',
              session: {
                ...task,
                turns: [{ ...task.turns[0], id: changed ? 'new-turn' : 'original-turn' }],
                queued_messages: saved ? [saved] : [],
              },
            }
          if (request.type === 'attachSession')
            return { type: 'sessionRuntime', runtimeId: 'runtime', supportsSteer: true }
          if (request.type === 'steer') return { type: 'ack' }
          throw new Error(`Unexpected ${request.type}`)
        },
      } as unknown as WakuClient
      const store = createFollowUpStore(
        () => {},
        async () => {},
        async () => {},
        `test-${changed}`,
      )
      store.setClient(client)
      let pending: QueuedPromptSaveUncertainError | undefined
      try {
        await store.enqueueSteer(task, 'steer')
      } catch (error) {
        if (!(error instanceof QueuedPromptSaveUncertainError)) throw error
        pending = error
      }
      expect(pending?.steerTurnId).toBe('original-turn')
      await store.checkUncertainSave(task.id, pending!.queuedMessage, pending!.steerTurnId)
      expect(requests.includes('steer')).toBe(!changed)
      if (changed) expect(store.errors[task.id]).toContain('original turn ended')
      store.setClient(null)
    }
  } finally {
    if (originalStorage) Object.defineProperty(globalThis, 'localStorage', originalStorage)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('a missing follow-up is never recreated and releasing recovery keeps its original draft', async () => {
  const task = newTask('project')
  const requests: string[] = []
  const client = {
    connected: true,
    async request(command: { type: string }) {
      requests.push(command.type)
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: false } }
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  const queue = createFollowUpStore(() => {}, async () => {}, async () => {})
  queue.setClient(client)
  const drafts = createComposerDraftStore(client)
  await drafts.load()
  drafts.edit(task, 'keep this')
  const message = { id: 'missing', content: 'keep this', durable: true } as QueuedMessage
  drafts.markUncertain(task.id, message.id, drafts.drafts[task.id]!.version, message)
  expect(await queue.checkUncertainSave(task.id, message, 'original')).toBe(false)
  expect(requests).toEqual(['getSettings', 'hydrateSession'])
  expect(drafts.beginSend(task.id)).toBe(false)
  await drafts.resolveUncertain(task, message.id, 'missing')
  expect(drafts.drafts[task.id]!.draft.text).toBe('keep this')
  expect(drafts.beginSend(task.id)).toBe(true)
  queue.setClient(null)
})

test('a delivered steer is recognized without resubmitting or attaching to the next turn', async () => {
  const task = newTask('project')
  const message = { id: 'sent', content: 'sent once', durable: true } as QueuedMessage
  const requests: string[] = []
  const queue = createFollowUpStore(() => {}, async () => {}, async () => {})
  queue.setClient({
    connected: true,
    async request(command: { type: string }) {
      requests.push(command.type)
      if (command.type !== 'hydrateSession') throw new Error(command.type)
      return { type: 'session', session: { ...task, messages: [{ id: message.id }] } }
    },
  } as unknown as WakuClient)
  expect(await queue.checkUncertainSave(task.id, message, 'original')).toBe(true)
  expect(requests).toEqual(['hydrateSession'])
  queue.setClient(null)
})

test('checking a saved steer without an original turn never picks a later running turn', async () => {
  const message = { id: 'pending', content: 'follow up', durable: true } as QueuedMessage
  const task = {
    ...newTask('project'),
    status: 'working',
    turns: [{ id: 'later', status: 'running', provider_turn_started: true }],
    queued_messages: [message],
  }
  const requests: string[] = []
  const queue = createFollowUpStore(() => {}, async () => {}, async () => {})
  queue.setClient({
    connected: true,
    async request(command: { type: string }) {
      requests.push(command.type)
      if (command.type !== 'hydrateSession') throw new Error(command.type)
      return { type: 'session', session: task }
    },
  } as unknown as WakuClient)
  expect(await queue.checkUncertainSave(task.id, message, null)).toBe(true)
  expect(requests.every((type) => type === 'hydrateSession')).toBe(true)
  expect(queue.queues[task.id]?.[0]?.id).toBe(message.id)
  queue.setClient(null)
})

test('a stale connection cannot confirm that a queued message is missing', async () => {
  const task = newTask('project')
  const message = { id: 'missing', content: 'follow up', durable: true } as QueuedMessage
  const queue = createFollowUpStore(() => {}, async () => {}, async () => {})
  const client = {
    connected: true,
    async request() {
      queue.setClient(null)
      queue.setClient(client)
      return { type: 'session', session: task }
    },
  } as unknown as WakuClient
  queue.setClient(client)
  await expect(queue.checkUncertainSave(task.id, message)).rejects.toThrow('connection changed')
  queue.setClient(null)
})
