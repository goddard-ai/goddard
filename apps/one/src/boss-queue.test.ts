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
  const saves: AgentSession[] = []
  let beforeMerge = () => {}
  let loseSave = false
  const client = {
    connected: true,
    subscribe: () => () => {},
    async request(command: Command, sessionId?: string) {
      switch (command.type) {
        case 'hydrateSession':
          return { type: 'session', session: JSON.parse(JSON.stringify(task)) }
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
        case 'saveTaskState': {
          const row = command.sessions[0]!
          saves.push(row)
          beforeMerge()
          const incoming = row.queued_messages ?? []
          if (row.detail_loaded !== false)
            task.queued_messages = task.queued_messages!.filter(
              (item) =>
                item.durable ||
                (item.source && item.source !== 'user') ||
                incoming.some((next) => next.id === item.id),
            )
          for (const item of incoming)
            if (
              !item.durable &&
              item.source === 'user' &&
              !task.queued_messages!.some((next) => next.id === item.id)
            )
              task.queued_messages!.push(structuredClone(item))
          if (loseSave) throw new Error('save acknowledgement lost')
          return { type: 'taskStateSaved', sessions: [JSON.parse(JSON.stringify(task))] }
        }
        case 'steer': {
          sent.push(command)
          const id = command.queuedMessage!.id
          task.queued_messages = task.queued_messages?.filter((item) => item.id !== id)
          task.messages.push({
            id,
            turn_id: 'turn',
            role: 'user',
            content: command.prompt,
            created_at: 2,
            streaming: false,
          })
          return { type: 'ack' }
        }
        case 'loadTaskState':
          return { type: 'taskState', projects: [] }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'rt', supportsSteer: true }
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
    saves,
    beforeMerge(fn: () => void) {
      beforeMerge = fn
    },
    loseSave() {
      loseSave = true
    },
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

test('appending a busy Boss follow-up preserves concurrent entries without uploading the transcript', async () => {
  const f = fixture()
  f.task.status = 'working'
  f.beforeMerge(() => f.task.queued_messages!.push({ ...prompt, id: 'concurrent' }))
  const id = await f.store.enqueue(f.task, 'next prompt')
  await Bun.sleep(0)
  expect(f.saves).toHaveLength(1)
  expect(f.saves[0]).toMatchObject({
    detail_loaded: false,
    messages: [],
    turns: [],
    transcript_blocks: [],
    queued_messages: [{ id, content: 'next prompt', source: 'user', durable: false }],
  })
  expect(f.store.queues.next?.map((item) => item.id)).toEqual(['carried', 'concurrent', id])
  expect(f.sent).toHaveLength(0)
})

test('a saved Boss follow-up drains after settlement and removal preserves other owners', async () => {
  const f = fixture()
  f.task.status = 'working'
  f.task.queued_messages = [{ ...prompt, id: 'agent', source: { agent: { sentBy: null } } }]
  const first = await f.store.enqueue(f.task, 'remove')
  const second = await f.store.enqueue(f.task, 'send')
  await Bun.sleep(0)
  await f.store.remove('next', first)
  await Bun.sleep(0)
  expect(f.task.queued_messages.map((item) => item.id)).toEqual(['agent', second])
  f.task.status = 'idle'
  await f.store.refresh('next')
  expect(f.sent).toMatchObject([
    { type: 'promptWithConfiguration', messageId: second, prompt: 'send' },
  ])
})

test('lost Boss save acknowledgement reconciles the same ID without appending twice', async () => {
  const f = fixture()
  f.task.status = 'working'
  f.loseSave()
  await expect(f.store.enqueue(f.task, 'unsure')).rejects.toThrow('may have been saved')
  const message = f.saves[0]!.queued_messages![0]!
  expect(await f.store.checkUncertainSave(f.task.id, message)).toBe(true)
  expect(f.saves).toHaveLength(1)
})

test('employee, private, planning and retired conversations cannot write the Boss queue', async () => {
  for (const mode of ['employee', 'private', 'planning', 'retired']) {
    const f = fixture()
    if (mode === 'employee') f.repoint()
    if (mode === 'private') f.task.incognito = true
    if (mode === 'planning') f.task.planning = {} as NonNullable<AgentSession['planning']>
    if (mode === 'retired') f.task.archived_at = 1
    await expect(f.store.enqueue(f.task, 'blocked')).rejects.toThrow()
    expect(f.saves).toHaveLength(0)
  }
})

test('steering reuses the exact Boss queue submission on its original running turn', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => values.set(key, value),
  }
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: storage })
  try {
    const f = fixture()
    f.task.status = 'working'
    f.task.turns = [
      {
        id: 'turn',
        status: 'running',
        provider_turn_started: true,
      } as AgentSession['turns'][number],
    ]
    const id = await f.store.enqueueSteer(f.task, 'steer this')
    await Bun.sleep(0)
    expect(f.store.errors.next).toBeUndefined()
    expect(f.sent).toMatchObject([
      { type: 'steer', prompt: 'steer this', queuedMessage: { id, content: 'steer this' } },
    ])
    expect(f.saves).toHaveLength(1)
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('changed content prevents removing a stale Boss queue chip', async () => {
  const f = fixture()
  await f.store.refresh('next')
  f.task.queued_messages![0]!.content = 'edited elsewhere'
  await expect(f.store.remove('next', 'carried')).rejects.toThrow('changed')
  expect(f.saves).toHaveLength(0)
})

test('ordinary GPUI follow-ups can be removed without dropping newer durable entries', async () => {
  const f = fixture()
  f.task.boss_managed = false
  f.task.status = 'failed'
  const newer = { ...prompt, id: 'newer', durable: true }
  f.task.queued_messages = [{ ...prompt, source: undefined }, newer]
  await f.store.refresh('next')
  await f.store.remove('next', 'carried')
  expect(f.saves).toHaveLength(1)
  expect(f.saves[0]!.queued_messages).toEqual([newer])
  expect(f.task.queued_messages).toEqual([newer])
  f.store.setClient(null)
})

test('removing a legacy follow-up refuses changed content or ownership', async () => {
  for (const patch of [{ content: 'edited' }, { durable: true }, { hidden: true }]) {
    const f = fixture()
    f.task.boss_managed = false
    f.task.status = 'failed'
    await f.store.refresh('next')
    Object.assign(f.task.queued_messages![0]!, patch)
    await expect(f.store.remove('next', 'carried')).rejects.toThrow('changed')
    expect(f.saves).toHaveLength(0)
    f.store.setClient(null)
  }
})

test('editing a legacy prompt removes the original after the draft is restored', async () => {
  const f = fixture()
  f.task.boss_managed = false
  f.task.status = 'failed'
  await f.store.refresh('next')
  await f.store.edit('next', 'carried', async (remove) => {
    expect(f.saves).toHaveLength(0)
    await remove()
  })
  expect(f.saves).toHaveLength(1)
  expect(f.task.queued_messages).toEqual([])
  f.store.setClient(null)
})
