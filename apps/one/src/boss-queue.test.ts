import { expect, test } from 'bun:test'
import type { Command, WakuClient, AgentSession, QueuedMessage } from '@waku/client'
import { createFollowUpStore } from './follow-up-store'
import { newTask } from './new-task'

const prompt: QueuedMessage = {
  id: 'carried',
  content: 'keep the prompt',
  display_content: 'display',
  created_at: 1,
  source: 'user',
  durable: false,
}

function fixture(loseAck = false) {
  const task: AgentSession = {
    ...newTask('project'),
    id: 'next',
    boss_managed: true,
    status: 'idle',
    queued_messages: [{ ...prompt }],
  }
  let current = true
  let observed = () => {}
  let roster = 'next'
  const sent: Command[] = []
  const client = {
    connected: true,
    async request(command: Command, sessionId?: string) {
      switch (command.type) {
        case 'hydrateSession':
          return { type: 'session', session: structuredClone(task) }
        case 'getSettings':
          return { type: 'settings', settings: { boss_experiment_enabled: true } }
        case 'boss':
          return {
            type: 'boss',
            result:
              command.operation.type === 'view'
                ? { type: 'state', state: { identity: { id: 'project' }, sessionId: roster } }
                : { type: 'session', session: task, project: { id: 'project', path: '/boss' } },
          }
        case 'loadTaskState':
          return { type: 'taskState', projects: [] }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'rt' }
        case 'workspace':
          return { type: 'ack' }
        case 'promptWithConfiguration':
          expect(sessionId).toBe(task.id)
          sent.push(command)
          if (loseAck) throw new Error('connection lost')
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const store = createFollowUpStore(
    () => {},
    async () => observed(),
    async () => {},
  )
  store.setClient(client)
  return {
    task,
    sent,
    store,
    rotate: () => store.rotateBoss('old', task.id, 'project', () => current),
    observe(fn: () => void) {
      observed = fn
    },
    retire() {
      current = false
    },
    repoint() {
      roster = 'other'
    },
  }
}

test('only an observed Boss swap releases a carried user prompt on an idle fresh conversation', async () => {
  const f = fixture()
  f.task.queued_messages!.unshift({ ...prompt, id: 'agent', source: { agent: { sentBy: null } } })
  await f.store.refresh('next')
  expect(f.sent).toHaveLength(0)
  await f.rotate()
  expect(f.store.errors.next).toBeUndefined()
  expect(f.sent).toMatchObject([
    {
      type: 'promptWithConfiguration',
      prompt: prompt.content,
      messageId: prompt.id,
      presentation: { displayContent: 'display', fromDurableQueue: false },
    },
  ])
  await f.store.refresh('next')
  expect(f.sent).toHaveLength(1)
})

test('rotation waits for idle and never adopts a changed or newly queued prompt', async () => {
  for (const mode of ['same', 'changed', 'added']) {
    const f = fixture()
    f.task.status = 'working'
    await f.rotate()
    expect(f.sent).toHaveLength(0)
    f.task.status = 'idle'
    if (mode === 'changed') f.task.queued_messages![0]!.content = 'changed'
    if (mode === 'added') f.task.queued_messages = [{ ...prompt, id: 'later' }]
    await f.store.refresh('next')
    expect(f.sent).toHaveLength(mode === 'same' ? 1 : 0)
  }
})

test('a rotation cannot release a stopped, hidden, archived, quarantined or foreign queue', async () => {
  for (const patch of [
    { turns: [{ id: 'turn', status: 'interrupted', interruption: 'you' }] },
    { queued_messages: [{ ...prompt, hidden: true }] },
    { archived_at: 1 },
    { quarantined: true },
    { project_id: 'other' },
    { boss_managed: false },
    { planning: {} },
    { incognito: true },
    { messages: [{ id: prompt.id }] },
  ]) {
    const f = fixture()
    Object.assign(f.task, patch)
    await f.rotate()
    expect(f.sent).toHaveLength(0)
  }
})

test('a changed roster, removed prompt or second rotation fences dispatch during attachment', async () => {
  for (const mode of ['roster', 'removed', 'retired', 'busy']) {
    const f = fixture()
    if (mode === 'roster') f.repoint()
    f.observe(() => {
      if (mode === 'removed') f.task.queued_messages = []
      if (mode === 'retired') f.retire()
      if (mode === 'busy') f.task.status = 'working'
    })
    await f.rotate()
    expect(f.sent).toHaveLength(0)
    expect(f.store.errors.next).toBeTruthy()
  }
})

test('carried messages drain once in queue order and later arrivals stay parked', async () => {
  const f = fixture()
  f.task.queued_messages!.push({ ...prompt, id: 'second' })
  await f.rotate()
  await f.store.refresh('next')
  expect(f.sent).toHaveLength(1)
  f.task.queued_messages!.shift()
  f.task.queued_messages!.push({ ...prompt, id: 'later' })
  await f.store.refresh('next')
  f.task.queued_messages!.shift()
  await f.store.refresh('next')
  expect(f.sent).toMatchObject([{ messageId: 'carried' }, { messageId: 'second' }])
})

test('a lost acknowledgement pauses the carried message across refreshes', async () => {
  const f = fixture(true)
  await f.rotate()
  expect(f.store.errors.next).toContain('may have been accepted')
  await f.store.refresh('next')
  expect(f.sent).toHaveLength(1)
})
