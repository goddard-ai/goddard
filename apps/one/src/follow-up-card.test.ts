import { expect, test } from 'bun:test'
import type { AgentSession, Command, QueuedMessage, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { cancelAgentPrompt, queueCardRows, queuePreview } from './follow-up-card'
import { createFollowUpStore } from './follow-up-store'
import { continuePrompt } from './continue-turn'
import { counselReviewPrompt } from './managed-chats'

const user: QueuedMessage = { id: 'user', content: 'first', created_at: 5, durable: true }
const agent: QueuedMessage = {
  id: 'agent',
  content: 'second',
  source: { agent: { sentBy: 'task' } },
  created_at: 6,
}
const task: AgentSession = { ...newTask('project'), id: 'worker', queued_messages: [agent] }
test('queue card merges the daemon slice without showing Boss notifications or preview duplicates', () => {
  const saved = { kind: 'legacy' as const, session: task }
  const rows = queueCardRows(task.id, [user], null, saved, false, new Set())
  expect(rows.map((row) => [row.message.id, row.daemon])).toEqual([
    ['user', false],
    ['agent', true],
  ])
  expect(queueCardRows(task.id, [user], task, null, true, new Set())).toEqual(rows.slice(0, 1))
  expect(queueCardRows(task.id, [user], task, null, false, new Set([user.id]))).toEqual(
    rows.slice(1),
  )
  expect(
    queueCardRows(task.id, [], { ...task, queued_messages: [] }, saved, false, new Set()),
  ).toEqual([])
  expect(queueCardRows('other', [], task, saved, false, new Set())).toEqual([])
})
test('hidden Continue and Counsel review are cancellable while private context stays hidden', () => {
  const hidden = { ...user, hidden: true }
  const entries = [
    hidden,
    { ...hidden, id: 'continue', content: continuePrompt },
    { ...hidden, id: 'review', content: counselReviewPrompt },
  ]
  const rows = queueCardRows(
    task.id,
    entries,
    { ...task, queued_messages: [{ ...agent, hidden: true, content: counselReviewPrompt }] },
    null,
    false,
    new Set(),
  )
  expect(rows.map((row) => [row.message.id, row.continuation])).toEqual([
    ['continue', true],
    ['review', true],
  ])
})
test('daemon cancellation targets only the selected agent message and requires acknowledgement', async () => {
  const calls: unknown[] = []
  const client = {
    connected: true,
    async request(command: Command, id: string) {
      calls.push([command, id])
      return { type: calls.length === 1 ? 'ack' : 'error' }
    },
  } as unknown as WakuClient
  await expect(cancelAgentPrompt(client, task.id, user)).rejects.toThrow('unavailable')
  await cancelAgentPrompt(client, task.id, agent)
  expect(calls).toEqual([[{ type: 'cancelQueuedPrompt', queuedMessageId: agent.id }, task.id]])
  await expect(cancelAgentPrompt(client, task.id, agent)).rejects.toThrow('confirm')
})
test('preview preserves typed headings and malformed atoms and chips only paired annotations', () => {
  const display_content = '> code\n\nFix\n\nReview \uFFF9paste\uFFFA'
  const content =
    'Annotation 1:\n> code\nComment: Fix\n\nWhen responding, refer to the annotations above by their label'
  expect(queuePreview({ ...user, display_content, content })).toEqual([
    { chip: true, text: 'Fix' },
    { chip: false, text: 'Review ' },
    { chip: true, text: 'paste' },
  ])
  expect(queuePreview({ ...user, display_content })[0]?.text).toBe('> code\n\nFix\n\nReview ')
  expect(queuePreview({ ...user, content: 'Keep \uFFF9text' })).toEqual([
    { chip: false, text: 'Keep text' },
  ])
})
test('sending after Stop rechecks durable and legacy prompts after attachment', async () => {
  for (const [durable, change] of [
    [true, null], [true, 'removed'], [false, null], [false, 'removed'], [false, 'provider'],
  ] as const) {
    const queued = { ...user, durable, id: 'next', content: 'send this' }
    const session = {
      ...newTask('project'),
      queued_messages: [user, queued],
      status: 'idle',
      turns: [{ id: 'turn', status: 'interrupted', interruption: 'you' }],
    } as AgentSession
    const sent: unknown[] = []
    const client = {
      connected: true,
      async request(command: Command) {
        switch (command.type) {
          case 'hydrateSession':
            return { type: 'session', session: structuredClone(session) }
          case 'loadTaskState':
            return {
              type: 'taskState',
              projects: [{ id: 'project', path: '/repo' }],
              sessions: [session],
            }
          case 'attachSession':
            if (change === 'removed') session.queued_messages = [user]
            if (change === 'provider') session.turns[0]!.interruption = 'provider'
            return { type: 'sessionRuntime', runtimeId: 'runtime' }
          case 'workspace':
            return { type: 'ack' }
          case 'promptWithConfiguration':
            sent.push(command)
            session.queued_messages = [user]
            return { type: 'ack' }
          default:
            throw new Error(command.type)
        }
      },
    } as unknown as WakuClient
    const store = createFollowUpStore(
      () => {},
      async () => {},
      async () => {},
    )
    store.setClient(client)
    await store.refresh(session.id)
    const send = store.steer(session.id, queued.id, queued)
    if (change) await expect(send).rejects.toThrow('changed')
    else await send
    expect(sent).toMatchObject(
      change
        ? []
        : [{ messageId: 'next', prompt: 'send this', presentation: { fromDurableQueue: durable } }],
    )
    expect(session.queued_messages).toEqual(change === 'provider' ? [user, queued] : [user])
    store.setClient(null)
  }
})

test('removing a legacy Continue keeps other prompts and refuses a changed entry', async () => {
  for (const changed of [false, true]) {
    const session = {
      ...newTask('p'),
      detail_loaded: true,
      queued_messages: [
        { id: 'resume', created_at: 1, content: continuePrompt, hidden: true },
        agent,
      ],
    }
    let writes = 0
    const store = createFollowUpStore(
      () => {},
      async () => {},
      async () => {},
    )
    store.setClient({
      connected: true,
      async request(command: Command) {
        if (command.type === 'hydrateSession')
          return { type: 'session', session: structuredClone(session) }
        if (command.type === 'saveTaskState') {
          writes++
          session.queued_messages = command.sessions[0]!.queued_messages!
          return { type: 'taskStateSaved', sessions: [session] }
        }
        throw new Error(command.type)
      },
    } as unknown as WakuClient)
    await store.refresh(session.id)
    if (changed) session.queued_messages[0]!.content = 'different'
    if (changed) await expect(store.remove(session.id, 'resume')).rejects.toThrow('changed')
    else await store.remove(session.id, 'resume')
    expect(writes).toBe(changed ? 0 : 1)
    if (!changed) expect(session.queued_messages).toEqual([agent])
    store.setClient(null)
  }
})

test('empty-field steering skips hidden, daemon and transcript rows and stays on its original turn', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const data = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      getItem: (key: string) => data.get(key) ?? null,
      setItem: (key: string, value: string) => data.set(key, value),
    },
  })
  try {
    const session = {
      ...newTask('project'),
      status: 'working',
      turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
      queued_messages: [
        { ...user, id: 'hidden', hidden: true },
        agent,
        { ...user, id: 'preview' },
        user,
        { ...user, id: 'last' },
      ],
    } as AgentSession
    const requests: Command[] = []
    const store = createFollowUpStore(
      () => {},
      async () => {},
      async () => {},
      'remote',
    )
    store.setClient({
      connected: true,
      subscribe: () => () => {},
      async request(command: Command) {
        if (command.type === 'hydrateSession')
          return { type: 'session', session: structuredClone(session) }
        if (command.type === 'attachSession')
          return { type: 'sessionRuntime', supportsSteer: true, runtimeId: 'runtime' }
        if (command.type === 'steer') {
          requests.push(command)
          return { type: 'ack' }
        }
        throw new Error(command.type)
      },
    } as unknown as WakuClient)
    await store.refresh(session.id)
    const transcript = new Set(['preview'])
    await store.steerOldest(session.id, transcript, 'previous')
    expect(requests).toHaveLength(0)
    await Promise.all([
      store.steerOldest(session.id, transcript, 'turn'),
      store.steerOldest(session.id, transcript, 'turn'),
    ])
    expect(requests).toMatchObject([{ type: 'steer', queuedMessage: { id: 'user' } }])
    store.setClient(null)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('pending writes display once and stay noninteractive until a matching acknowledgement', async () => {
  const session = { ...newTask('p'), status: 'working' as const }
  const store = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  const writes: QueuedMessage[] = []
  const saved: QueuedMessage[] = []
  const replies: ((ok: boolean) => void)[] = []
  store.setClient({
    connected: true,
    async request(command: Command) {
      if (command.type === 'hydrateSession')
        return { type: 'session', session: { ...session, queued_messages: saved.slice() } }
      if (command.type !== 'setDesktopQueuedPrompt' || !command.message)
        throw new Error(command.type)
      const message = command.message
      writes.push(message)
      return new Promise((resolve) =>
        replies.push((ok) => {
          if (ok) saved.push(message)
          resolve({ type: ok ? 'ack' : 'error' })
        }),
      )
    },
  } as unknown as WakuClient)
  const first = store.enqueue(session, 'one')
  const second = store.enqueue(session, 'two')
  const pending = () => store.pendingWrites[session.id]?.map((row) => row.content) ?? []
  expect(writes.map((row) => row.content)).toEqual(['one'])
  expect(pending()).toEqual(['one', 'two'])
  expect(store.queues[session.id]).toBeUndefined()
  const row = writes[0]!
  const render = (queue: QueuedMessage[], hidden = new Set<string>()) =>
    queueCardRows(session.id, queue, null, null, false, hidden, [row])
  expect(render([])[0]?.saving).toBe(true)
  expect(render([row])).toHaveLength(1)
  expect(render([row])[0]?.saving).toBe(true)
  expect(render([row], new Set([row.id]))).toEqual([])
  await expect(store.remove(session.id, row.id)).rejects.toThrow('finish saving')
  await expect(store.steer(session.id, row.id)).rejects.toThrow('finish saving')
  await expect(store.edit(session.id, row.id, async () => {})).rejects.toThrow('finish updating')
  replies[0]!(true)
  await first
  expect(writes.map((row) => row.content)).toEqual(['one', 'two'])
  expect(pending()).toEqual(['two'])
  expect(store.queues[session.id]?.map((row) => row.content)).toEqual(['one'])
  replies[1]!(false)
  await expect(second).rejects.toThrow('may have completed')
  expect(pending()).toEqual([])
  expect(store.queues[session.id]?.map((row) => row.content)).toEqual(['one'])
  store.setClient(null)
})

test('a stale save cannot publish or remove pending rows on a replacement connection', async () => {
  const session = newTask('project')
  const store = createFollowUpStore(
    () => {},
    async () => {},
    async () => {},
  )
  function connect() {
    let finish!: () => void
    store.setClient({
      connected: true,
      async request(command: Command) {
        if (command.type === 'hydrateSession') return { type: 'session', session }
        return new Promise((resolve) => {
          finish = () => resolve({ type: 'ack' })
        })
      },
    } as unknown as WakuClient)
    return () => finish()
  }
  const finishOld = connect()
  const old = store.enqueue(session, 'old')
  const finishNext = connect()
  expect(store.pendingWrites[session.id]).toBeUndefined()
  const next = store.enqueue(session, 'next')
  finishOld()
  await expect(old).rejects.toThrow('connection changed')
  expect(store.pendingWrites[session.id]?.map((row) => row.content)).toEqual(['next'])
  expect(store.queues[session.id]).toBeUndefined()
  finishNext()
  await next
  expect(store.pendingWrites[session.id]).toBeUndefined()
  store.setClient(null)
})

test('only a matching rejection releases a saved steer, even if its acknowledgement was lost', async () => {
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
    for (const lost of [false, true]) {
      const session = {
        ...newTask('project'),
        status: 'working',
        turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
        queued_messages: [user],
      } as AgentSession
      let attempts = 0
      let listener: ((data: { event: { kind: string; payload: unknown } }) => void) | undefined
      const reject = (submissionId: string, hidden = false) =>
        listener?.({ event: { kind: 'steerRejected', payload: { submissionId, hidden } } })
      const client = {
        connected: true,
        subscribe(_task: string, _runtime: string, receive: typeof listener) {
          listener = receive
          reject(user.id) // Buffered before the new request.
          return () => { listener = undefined }
        },
        async request(command: Command) {
          if (command.type === 'hydrateSession') return { type: 'session', session: structuredClone(session) }
          if (command.type === 'attachSession')
            return { type: 'sessionRuntime', runtimeId: 'runtime', supportsSteer: true }
          if (command.type === 'steer') {
            if (++attempts === 1 && lost) throw new Error('lost reply')
            return { type: 'ack' }
          }
          throw new Error(command.type)
        },
      } as unknown as WakuClient
      const store = createFollowUpStore(() => {}, async () => {}, async () => {})
      store.setClient(client)
      const first = store.steer(session.id, user.id)
      if (lost) await expect(first).rejects.toThrow('delivery could not be confirmed')
      else await first
      reject('other')
      reject(user.id, true)
      await expect(store.steer(session.id, user.id)).rejects.toThrow('delivery could not be confirmed')
      expect(attempts).toBe(1)
      reject(user.id)
      expect(listener).toBeUndefined()
      await Bun.sleep(0)
      expect(store.steering[user.id]).toBeUndefined()
      expect(store.errors[session.id]).toBeUndefined()
      expect(store.queues[session.id]).toEqual([user])
      await store.steer(session.id, user.id)
      expect(attempts).toBe(2)
      store.setClient(null)
      expect(listener).toBeUndefined()
    }
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})
