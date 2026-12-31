import { existingCheckoutReply } from './existing-checkout.fixture'
import { expect, test } from 'bun:test'
import type { AgentSession, QueuedMessage, WakuClient } from '@waku/client'
import { createFollowUpStore } from './follow-up-store'
import { newTask } from './new-task'
import { expandKnownTaskWorkItems, rememberComposerWorkItems } from './composer-work-items'
import { sendPrompt } from './send-prompt'

const item = {
  kind: 'issue' as const,
  number: 42,
  title: 'Repair search',
  url: 'https://github.com/a/b/issues/42',
  state: 'open' as const,
}
const expanded = 'Fix GitHub issue #42 "Repair search" (https://github.com/a/b/issues/42)'

test('direct and queued delivery expand provider text while retaining the original message', async () => {
  let task = newTask('project')
  const calls: any[] = []
  const client = {
    connected: true,
    request: async (command: any) => {
      const checkout = existingCheckoutReply(command)
      if (checkout) return checkout
      calls.push(command)
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'workspace' || command.type === 'promptWithConfiguration')
        return { type: 'ack' }
      throw new Error(`Unexpected ${command.type}`)
    },
  } as unknown as WakuClient
  rememberComposerWorkItems(client, '/repo', [item])
  await sendPrompt(client, task, 'Fix #42', async () => {})
  expect(calls.find((call) => call.type === 'promptWithConfiguration')).toMatchObject({
    prompt: expanded,
    presentation: { content: 'Fix #42', displayContent: 'Fix #42', fromDurableQueue: false },
  })
  const queued = { id: 'queue', content: 'Fix #42', durable: true } as QueuedMessage
  task = {
    ...task,
    queued_messages: [queued],
    turns: [{ id: 'previous', status: 'completed' }],
  } as AgentSession
  await sendPrompt(client, task, queued.content, async () => {}, queued)
  expect(calls.filter((call) => call.type === 'promptWithConfiguration').at(-1)).toMatchObject({
    prompt: expanded,
    presentation: { content: 'Fix #42', fromDurableQueue: true },
  })
  const other = {
    ...task,
    workspace: { kind: 'worktree', path: '/other' },
    queued_messages: [],
  } as AgentSession
  task = other
  await sendPrompt(client, other, 'Fix #42', async () => {})
  expect(calls.filter((call) => call.type === 'promptWithConfiguration').at(-1)).toMatchObject({
    prompt: 'Fix #42',
    presentation: null,
  })
})

test('steers use references learned by another task in the same workspace and keep durable text', async () => {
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
    const task = {
      ...newTask('project'),
      status: 'working',
      turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
    } as AgentSession
    let saved: QueuedMessage | undefined
    let sent: any
    const client = {
      connected: true,
      subscribe: () => () => {},
      request: async (command: any) => {
        if (command.type === 'setDesktopQueuedPrompt') {
          saved = command.message
          return { type: 'ack' }
        }
        if (command.type === 'hydrateSession')
          return { type: 'session', session: { ...task, queued_messages: saved ? [saved] : [] } }
        if (command.type === 'loadTaskState')
          return {
            type: 'taskState',
            projects: [{ id: 'project', path: '/repo' }],
            sessions: [task],
          }
        if (command.type === 'attachSession')
          return { type: 'sessionRuntime', runtimeId: 'runtime', supportsSteer: true }
        if (command.type === 'steer') {
          if (command.queuedMessage.content !== command.prompt)
            throw new Error('a steer must carry a visible user submission')
          if (!saved || command.queuedMessage.id !== saved.id || (!saved.durable && command.prompt !== saved.content))
            throw new Error('the saved follow-up no longer exists')
          sent = command
          return { type: 'ack' }
        }
        throw new Error(`Unexpected ${command.type}`)
      },
    } as unknown as WakuClient
    rememberComposerWorkItems(client, '/repo', [item])
    const store = createFollowUpStore(
      () => {},
      async () => {},
      async () => {},
      'mention-test',
    )
    store.setClient(client)
    await store.enqueueSteer(task, 'Fix #42')
    expect(saved).toMatchObject({ content: 'Fix #42', display_content: 'Fix #42', durable: true })
    expect(sent).toMatchObject({
      prompt: expanded,
      queuedMessage: { id: saved?.id, content: expanded, display_content: 'Fix #42' },
    })
    saved = { ...saved!, id: 'legacy', display_content: null }
    sent = undefined
    await store.steer(task.id, 'legacy')
    expect(sent).toMatchObject({
      prompt: 'Fix #42',
      queuedMessage: { id: 'legacy', content: 'Fix #42', display_content: null },
    })
    saved = { ...saved!, id: 'gpui', display_content: 'Fix #42', durable: false }
    sent = undefined
    await store.steer(task.id, 'gpui')
    expect(sent).toMatchObject({
      prompt: 'Fix #42',
      queuedMessage: { id: 'gpui', content: 'Fix #42', display_content: 'Fix #42', durable: false },
    })
    store.setClient(null)
  } finally {
    if (originalStorage) Object.defineProperty(globalThis, 'localStorage', originalStorage)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('a task moved during workspace resolution cannot use stale references', async () => {
  const task = newTask('project')
  const client = {
    request: async () => ({
      type: 'taskState',
      projects: [{ id: 'project', path: '/repo' }],
      sessions: [{ ...task, workspace: { kind: 'worktree', path: '/other' } }],
    }),
  } as unknown as WakuClient
  rememberComposerWorkItems(client, '/repo', [item])
  await expect(expandKnownTaskWorkItems(client, task, 'Fix #42')).rejects.toThrow(
    'workspace changed',
  )
})
