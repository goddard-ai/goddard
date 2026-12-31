import { existingCheckoutReply } from './existing-checkout.fixture'
import { newTask } from './new-task'
import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createFollowUpStore } from './follow-up-store'

test('rewind exclusivity waits for an in-flight follow-up refresh and blocks mutations', async () => {
  let finish!: (response: unknown) => void
  const response = new Promise((resolve) => {
    finish = resolve
  })
  const client = { request: () => response } as unknown as WakuClient
  const store = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  store.setClient(client)
  const refresh = store.refresh('task')
  expect(store.beginExclusive('task')).toBe(false)
  finish({ type: 'session', session: { id: 'task', messages: [], turns: [], queued_messages: [] } })
  await refresh
  expect(store.beginExclusive('task')).toBe(true)
  await expect(store.remove('task', 'queued')).rejects.toThrow('being rewound')
  store.setClient(null)
  store.endExclusive('task')
})

test('a fork holds the queue until completion and reports the active operation', async () => {
  const store = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  const client = {} as WakuClient
  store.setClient(client)
  expect(store.beginExclusive('task', 'fork')).toBe(true)
  expect(store.beginExclusive('task')).toBe(false)
  expect(store.allowsComposerSend('task', client)).toBe(false)
  await expect(store.remove('task', 'queued')).rejects.toThrow('being forked')
  store.setClient(null)
  store.endExclusive('task')
  store.setClient(client)
  expect(store.allowsComposerSend('task', client)).toBe(true)
})

test('editing holds the local queue until the draft and removal finish', async () => {
  let release!: () => void
  const waiting = new Promise<void>((resolve) => {
    release = resolve
  })
  const calls: string[] = []
  const client = {
    request: async (command: { type: string }) => {
      calls.push(command.type)
      if (command.type === 'setDesktopQueuedPrompt') return { type: 'ack' }
      if (command.type === 'hydrateSession')
        return {
          type: 'session',
          session: { id: 'task', messages: [], turns: [], queued_messages: [] },
        }
      throw new Error('Unexpected queue request')
    },
  } as unknown as WakuClient
  const store = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  store.setClient(client)
  const editing = store.edit('task', 'queued', async (remove) => {
    await waiting
    await remove()
  })
  await store.refresh('task')
  expect(calls).toEqual([])
  await expect(store.remove('task', 'queued')).rejects.toThrow('being edited')
  store.setClient(null)
  store.setClient(client)
  await store.refresh('task')
  expect(calls).toEqual([])
  expect(store.beginExclusive('task')).toBe(false)
  await expect(store.remove('task', 'queued')).rejects.toThrow('being edited')
  release()
  await expect(editing).rejects.toThrow('connection changed')
  expect(calls.filter((type) => type === 'setDesktopQueuedPrompt')).toHaveLength(0)
})

test('archive cleanup queues behind running work and resumes only its own message after a user stop', async () => {
  for (const mode of ['busy', 'stopped', 'provider', 'failed', 'idle']) {
    const task = newTask('project')
    task.workspace = { kind: 'worktree', path: '/checkout', name: 'topic' }
    task.status = mode === 'busy' ? 'working' : mode === 'failed' ? 'failed' : 'idle'
    const turn = {
      id: 'first',
      status:
        mode === 'busy'
          ? 'running'
          : mode === 'idle'
            ? 'completed'
            : mode === 'failed'
              ? 'failed'
              : 'interrupted',
      interruption: mode === 'stopped' ? 'you' : 'provider',
    } as (typeof task.turns)[number]
    task.turns = [turn]
    task.queued_messages = []
    const sent: string[] = []
    const store = createFollowUpStore(
      () => {},
      async () => {},
      async () => {},
    )
    store.setClient({
      connected: true,
      async request(command: any) {
        const checkout = existingCheckoutReply(command)
        if (checkout) return checkout
        switch (command.type) {
          case 'setDesktopQueuedPrompt':
            task.queued_messages!.push(command.message)
            return { type: 'ack' }
          case 'hydrateSession':
            return { type: 'session', session: task }
          case 'loadTaskState':
            return {
              type: 'taskState',
              projects: [{ id: 'project', path: '/repo' }],
              sessions: [task],
            }
          case 'attachSession':
            return { type: 'sessionRuntime', runtimeId: 'runtime' }
          case 'promptWithConfiguration':
            sent.push(command.prompt)
            return { type: 'ack' }
          case 'workspace':
            return { type: 'workspace', result: { type: 'ack' } }
          default:
            throw new Error(command.type)
        }
      },
    } as unknown as WakuClient)
    if (mode === 'stopped') await store.enqueue(task, 'Leave this paused')
    const id = await store.enqueueArchiveCleanup(task)
    await Bun.sleep(0)
    expect(store.errors[task.id]).toBeUndefined()
    const cleanup = task.queued_messages!.find((item) => item.id === id)!
    expect(cleanup.content).toContain('goddard-agent archive ' + task.id)
    expect(cleanup.content).toContain('do not discard changes or push without authorization')
    if (mode === 'busy') {
      expect(sent).toEqual([])
      task.status = 'idle'
      turn.status = 'completed'
      await store.refresh(task.id)
    }
    expect(sent).toEqual(mode === 'provider' ? [] : [cleanup.content])
    store.setClient(null)
  }
})

test('a parked Continue drains only after an observed turn settles without manual Stop', async () => {
  for (const mode of ['complete', 'stopped', 'history', 'agent', 'failed', 'replaced', 'retry']) {
    const task = newTask('project')
    task.workspace = { kind: 'worktree', path: '/checkout', name: 'topic' }
    const turn = {
      id: 'first',
      status: 'running',
      provider_turn_started: true,
    } as (typeof task.turns)[number]
    task.turns = [turn]
    task.status = 'working'
    task.queued_messages = [
      {
        id: 'parked',
        content: 'Continue the current task if able.',
        hidden: true,
        created_at: 1,
        source: mode === 'agent' ? { agent: { sentBy: null } } : 'user',
      },
    ]
    const sent: unknown[] = []
    let attempts = 0
    const store = createFollowUpStore(
      () => {},
      async () => {},
      async () => {
        if (mode === 'retry' && ++attempts === 1) throw new Error('Not ready')
      },
    )
    store.setClient({
      connected: true,
      async request(command: { type: string }) {
        const checkout = existingCheckoutReply(command)
        if (checkout) return checkout
        switch (command.type) {
          case 'hydrateSession':
            return { type: 'session', session: task }
          case 'loadTaskState':
            return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
          case 'attachSession':
            return { type: 'sessionRuntime', runtimeId: 'runtime' }
          case 'promptWithConfiguration':
            sent.push(command)
            return { type: 'ack' }
          case 'workspace':
            return { type: 'workspace', result: { type: 'ack' } }
          default:
            throw new Error(command.type)
        }
      },
    } as unknown as WakuClient)
    if (mode !== 'history') await store.refresh(task.id)
    task.status = mode === 'failed' ? 'failed' : 'idle'
    turn.status = mode === 'stopped' ? 'interrupted' : mode === 'failed' ? 'failed' : 'completed'
    if (mode === 'stopped') turn.interruption = 'you'
    if (mode === 'replaced') turn.id = 'newer'
    await store.refresh(task.id)
    if (mode === 'retry') {
      expect(store.errors[task.id]).toBe('Not ready')
      store.retry(task.id)
      await Bun.sleep(0)
    }
    await store.refresh(task.id)
    expect(store.errors[task.id]).toBeUndefined()
    if (mode === 'complete' || mode === 'failed' || mode === 'retry') {
      expect(sent).toHaveLength(1)
      expect(sent[0]).toMatchObject({
        hidden: true,
        messageId: 'parked',
        presentation: { fromDurableQueue: false },
      })
    } else expect(sent).toEqual([])
  }
})
