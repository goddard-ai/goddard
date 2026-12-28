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
test('sending a selected durable follow-up after Stop rechecks its identity after attachment', async () => {
  for (const changed of [false, true]) {
    const queued = { ...user, id: 'next', content: 'send this' }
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
            if (changed) session.queued_messages = [user]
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
    if (changed) await expect(send).rejects.toThrow('changed')
    else await send
    expect(sent).toMatchObject(
      changed
        ? []
        : [{ messageId: 'next', prompt: 'send this', presentation: { fromDurableQueue: true } }],
    )
    expect(session.queued_messages).toEqual([user])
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
