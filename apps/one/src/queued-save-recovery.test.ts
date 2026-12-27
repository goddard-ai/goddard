import { expect, test } from 'bun:test'
import type { AgentSession, QueuedMessage, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { createFollowUpStore, QueuedPromptSaveUncertainError } from './follow-up-store'
import { newTask } from './new-task'

test('a lost queue acknowledgement retries the same message and preserves a newer draft', async () => {
  const task = { ...newTask('project'), status: 'working' } as AgentSession
  const requests: Array<{ queuedMessageId: string; message: QueuedMessage }> = []
  let saved: QueuedMessage | undefined
  const client = {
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
  await followUps.retryUncertainSave(task.id, uncertain!.queuedMessage)
  await drafts.resolveUncertain(task, uncertain!.queuedMessage.id)
  expect(requests).toHaveLength(2)
  expect(requests[1]!.queuedMessageId).toBe(requests[0]!.queuedMessageId)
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
      await store.retryUncertainSave(task.id, pending!.queuedMessage, pending!.steerTurnId)
      expect(requests.includes('steer')).toBe(!changed)
      if (changed) expect(store.errors[task.id]).toContain('original turn ended')
      store.setClient(null)
    }
  } finally {
    if (originalStorage) Object.defineProperty(globalThis, 'localStorage', originalStorage)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})
