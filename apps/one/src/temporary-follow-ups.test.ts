import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { createFollowUpStore } from './follow-up-store'
import { newTask } from './new-task'
import type { AnnotationSubmission } from './annotation-submission'

test('temporary annotated follow-ups keep their editable draft across a client reconnect', async () => {
  const task = { ...newTask('project'), incognito: true, status: 'working' } as AgentSession
  const makeClient = () => ({
    connected: true,
    request: async () => ({ type: 'session', session: task }),
  }) as unknown as WakuClient
  const annotations = {
    providerPrefix: 'Annotation 1:\n',
    bubble: 'please fix',
    human: 'please fix',
    draft: { text: 'please fix', annotations: [{ id: 1, message_id: 'message', spans: [] }] },
  } as AnnotationSubmission
  const store = createFollowUpStore(() => {}, async () => {}, async () => {})
  store.setClient(makeClient())
  const id = await store.enqueue(task, 'please fix', [], annotations)
  const message = store.queues[task.id]!.find((item) => item.id === id)!
  store.setClient(null)
  expect(store.annotationDraft(task.id, message)).toBeNull()
  store.setClient(makeClient())
  await store.refresh(task.id)
  expect(store.annotationDraft(task.id, message)).toEqual(annotations.draft)
  expect(store.annotationDraft(task.id, { ...message, content: 'changed' })).toBeNull()
  await store.remove(task.id, id)
  expect(store.annotationDraft(task.id, message)).toBeNull()
  store.setClient(null)
})

test('temporary follow-ups stay in memory and send after the running turn completes', async () => {
  let task = {
    ...newTask('project'),
    incognito: true,
    status: 'working',
    turns: [{ id: 'first', status: 'running' }],
  } as AgentSession
  const commands: any[] = []
  const client = {
    connected: true,
    request: async (command: any) => {
      commands.push(command)
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'workspace' || command.type === 'promptWithConfiguration')
        return { type: 'ack' }
      throw new Error(`Unexpected ${command.type}`)
    },
  } as unknown as WakuClient
  const store = createFollowUpStore(() => {}, async () => {}, async () => {})
  store.setClient(client)
  const id = await store.enqueue(task, 'private follow-up')
  expect(store.queues[task.id]?.[0]).toMatchObject({ id, durable: false })
  expect(commands.some((command) => command.type === 'setDesktopQueuedPrompt')).toBe(false)
  task = { ...task, status: 'idle', turns: [{ id: 'first', status: 'completed' }] } as AgentSession
  // An initial refresh may still be finishing after enqueue.
  await new Promise((resolve) => setTimeout(resolve, 0))
  await store.refresh(task.id)
  expect(commands.find((command) => command.type === 'promptWithConfiguration')).toMatchObject({
    messageId: id,
    prompt: 'private follow-up',
    presentation: { content: 'private follow-up', fromDurableQueue: false },
  })
  expect(store.queues[task.id]).toEqual([])
  store.setClient(null)
})

test.each(['connection lost', 'unexpected response'])(
  'a temporary delivery with %s never triggers an automatic replay', async (failure) => {
  const originalStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const writes: string[] = []
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: { getItem: () => null, setItem: (key: string) => writes.push(key) },
  })
  try {
    let task = {
      ...newTask('project'),
      incognito: true,
      status: 'working',
      turns: [{ id: 'first', status: 'running' }],
    } as AgentSession
    let sent = 0
    const client = {
      connected: true,
      request: async (command: any) => {
        if (command.type === 'hydrateSession') return { type: 'session', session: task }
        if (command.type === 'loadTaskState')
          return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
        if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
        if (command.type === 'workspace') return { type: 'ack' }
        if (command.type === 'promptWithConfiguration') {
          sent++
          if (command.prompt === 'second follow-up') return { type: 'ack' }
          if (failure === 'unexpected response') return { type: 'unexpected' }
          throw new Error('connection lost')
        }
        throw new Error(`Unexpected ${command.type}`)
      },
    } as unknown as WakuClient
    const store = createFollowUpStore(() => {}, async () => {}, async () => {})
    store.setClient(client)
    const id = await store.enqueue(task, 'private follow-up')
    await store.enqueue(task, 'second follow-up')
    await new Promise((resolve) => setTimeout(resolve, 0))
    task = { ...task, status: 'idle', turns: [{ id: 'first', status: 'completed' }] } as AgentSession
    await store.refresh(task.id)
    expect(sent).toBe(1)
    expect(store.queues[task.id]?.[0]?.id).toBe(id)
    store.setClient(null)
    store.setClient(client)
    await store.refresh(task.id)
    expect(sent).toBe(1)
    expect(store.errors[task.id]).toContain('may have been sent')
    expect(writes).toEqual([])
    await store.remove(task.id, id)
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(sent).toBe(2)
    expect(store.errors[task.id]).toBeUndefined()
    expect(store.queues[task.id]).toEqual([])
    store.setClient(null)
  } finally {
    if (originalStorage) Object.defineProperty(globalThis, 'localStorage', originalStorage)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('reconnecting during a temporary delivery does not send it a second time', async () => {
  let task = {
    ...newTask('project'), incognito: true, status: 'working',
    turns: [{ id: 'first', status: 'running' }],
  } as AgentSession
  let release!: () => void
  let started!: () => void
  const waiting = new Promise<void>((resolve) => { release = resolve })
  const dispatch = new Promise<void>((resolve) => { started = resolve })
  let sent = 0
  const client = {
    connected: true,
    request: async (command: any) => {
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'workspace') return { type: 'ack' }
      if (command.type === 'promptWithConfiguration') {
        sent++
        started()
        await waiting
        return { type: 'ack' }
      }
      throw new Error(`Unexpected ${command.type}`)
    },
  } as unknown as WakuClient
  const store = createFollowUpStore(() => {}, async () => {}, async () => {})
  store.setClient(client)
  const id = await store.enqueue(task, 'private follow-up')
  await new Promise((resolve) => setTimeout(resolve, 0))
  task = { ...task, status: 'idle', turns: [{ id: 'first', status: 'completed' }] } as AgentSession
  const sending = store.refresh(task.id)
  await dispatch
  store.setClient(null)
  store.setClient(client)
  await store.refresh(task.id)
  expect(sent).toBe(1)
  release()
  await sending
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(sent).toBe(1)
  expect(store.errors[task.id]).toContain('may have been sent')
  // The next snapshot can reveal that the original request landed.
  task = { ...task, messages: [{ id, role: 'user', turn_id: 'next' }] } as AgentSession
  await store.refresh(task.id)
  expect(store.queues[task.id]).toEqual([])
  expect(store.errors[task.id]).toBeUndefined()
  expect(sent).toBe(1)
  store.setClient(null)
})

test.each(['steerAccepted', 'steerRejected', 'processExited', 'lostAcknowledgement'] as const)(
  'a temporary steer waits for %s before releasing the queued message',
  async (kind) => {
    let task = {
      ...newTask('project'),
      incognito: true,
      status: 'working',
      turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
    } as AgentSession
    const commands: any[] = []
    let emit: ((event: { event: { kind: string; payload: unknown } }) => void) | undefined
    const client = {
      connected: true,
      subscribe(_task: string, _runtime: string, listener: typeof emit) {
        emit = listener
        return () => { emit = undefined }
      },
      async request(command: any) {
        commands.push(command)
        if (kind === 'lostAcknowledgement' && command.type === 'steer')
          throw new Error('Request timed out')
        if (command.type === 'hydrateSession') return { type: 'session', session: task }
        if (command.type === 'attachSession')
          return { type: 'sessionRuntime', runtimeId: 'runtime', supportsSteer: true }
        if (command.type === 'loadTaskState')
          return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }] }
        return { type: 'ack' }
      },
    } as unknown as WakuClient
    const store = createFollowUpStore(() => {}, async () => {}, async () => {})
    store.setClient(client)
    const id = await store.enqueueSteer(task, 'private steer')
    expect(commands.find((item) => item.type === 'steer')?.queuedMessage).toMatchObject({
      id, durable: false,
    })
    expect(commands.some((item) => item.type === 'setDesktopQueuedPrompt')).toBe(false)
    task = { ...task, status: 'idle', turns: [{ id: 'turn', status: 'completed' }] } as AgentSession
    await new Promise((resolve) => setTimeout(resolve, 0))
    await store.refresh(task.id)
    expect(store.queues[task.id]?.map((item) => item.id)).toEqual([id])
    expect(commands.filter((item) => item.type === 'promptWithConfiguration')).toHaveLength(0)
    if (kind !== 'lostAcknowledgement') emit?.({ event: { kind, payload: { submissionId: id } } })
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(commands.filter((item) => item.type === 'promptWithConfiguration')).toHaveLength(
      kind === 'steerRejected' ? 1 : 0,
    )
    if (kind === 'processExited' || kind === 'lostAcknowledgement') {
      expect(store.errors[task.id]).toContain('may have been sent')
      expect(store.steering[id]).toBeUndefined()
      expect(store.queues[task.id]?.map((item) => item.id)).toEqual([id])
      await expect(store.edit(task.id, id, (remove) => remove())).rejects.toThrow('Check the transcript')
      await store.remove(task.id, id)
      expect(emit).toBeUndefined()
    }
    expect(store.queues[task.id]).toEqual([])
    store.setClient(null)
  },
)
