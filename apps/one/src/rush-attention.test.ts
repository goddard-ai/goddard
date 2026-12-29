import { expect, test } from 'bun:test'
import type { AgentSession, SequencedEvent, WakuClient } from '@waku/client'
import { remoteComposerActions } from './remote-composer'
import { newTask } from './new-task'
import { createLiveRuntimeStore } from './live-runtime-store'
import { createRushAttention, type RushTarget } from './rush-attention'

const flush = () => new Promise<void>((resolve) => setTimeout(resolve, 0))
function fixture() {
  const pages: RushTarget[] = []
  const reads = new Map<string, (value: AgentSession) => void>()
  const listeners = new Set<(event: SequencedEvent) => void>()
  const client = {
    connected: true,
    subscribeRuntimeControls(fn: (event: SequencedEvent) => void) {
      listeners.add(fn)
      return () => listeners.delete(fn)
    },
    request({ sessionId }: { sessionId: string }) {
      return new Promise((resolve) =>
        reads.set(sessionId, (session) => resolve({ type: 'session', session })),
      )
    },
  } as unknown as WakuClient
  const attention = createRushAttention((page) => {
    if (page) pages.push(page)
  })
  function row(
    id: string,
    status: AgentSession['status'] = 'working',
    patch: Partial<AgentSession> = {},
  ): RushTarget {
    return {
      key: id,
      client,
      identity: client,
      enabled: true,
      task: { ...newTask('project'), id, status, ...patch },
    }
  }
  function emit(id: string, requestId: string, kind = 'permission') {
    for (const listener of listeners)
      listener({
        sessionId: id,
        epoch: 'epoch',
        runtimeId: 'runtime',
        event: { kind, payload: { requestId, questions: [{}] } },
      } as SequencedEvent)
  }
  function settle(id: string, status = 'completed', patch: Partial<AgentSession> = {}) {
    reads.get(id)!({ ...row(id, 'idle').task, turns: [{ id: 'turn', status } as any], ...patch })
  }
  return { pages, attention, row, emit, settle, listeners }
}

test('Rush serializes waiting tasks, skips selection, and stale dismissal cannot close the next task', () => {
  const { attention, row, pages, listeners } = fixture()
  const targets = ['a', 'b', 'c'].map((id) => row(id, 'waiting'))
  attention.observe(targets, 'a', true)
  expect(pages).toHaveLength(0)
  attention.observe(targets, null)
  expect(pages.map((p) => p.key)).toEqual(['b'])
  attention.dismiss(pages[0])
  attention.dismiss(pages[0])
  expect(pages.map((p) => p.key)).toEqual(['b', 'c'])
  attention.dismiss(pages[1])
  attention.observe(targets, null)
  expect(pages).toHaveLength(2)
  attention.clear()
  expect(listeners.size).toBe(0)
})

test('Rush coalesces catalog and runtime requests but accepts a new question after dismissal', () => {
  const { attention, row, pages, emit } = fixture()
  attention.observe([row('a')], null)
  emit('a', 'one')
  attention.dismiss(pages[0])
  attention.observe([row('a', 'waiting')], null)
  emit('a', 'one')
  emit('a', 'two', 'userInputRequested')
  expect(pages).toHaveLength(2)
  attention.dismiss(pages[1])
  attention.observe([row('a', 'waiting'), row('b', 'waiting')], null)
  attention.dismiss(pages[2])
  emit('b', 'snapshot')
  expect(pages).toHaveLength(3)
})

test('slow completion hydration preserves FIFO and dropping a host discards pending attention', async () => {
  const { attention, row, pages, settle } = fixture()
  attention.observe([row('a'), row('b')], null)
  attention.observe([row('a', 'idle'), row('b', 'idle')], null)
  settle('b')
  await flush()
  expect(pages).toHaveLength(0)
  settle('a')
  await flush()
  expect(pages.map((p) => p.key)).toEqual(['a'])
  attention.observe([row('a', 'idle'), { ...row('b', 'idle'), identity: {} }], null)
  attention.dismiss(pages[0])
  expect(pages).toHaveLength(1)
})

test('Rush ignores successful continuing work and cancelled turns, and surfaces failure or goal stop', async () => {
  const { attention, row, pages, settle } = fixture()
  const goal = { objective: 'work', status: 'active' as const, timeUsedSeconds: 1, tokensUsed: 4 }
  const ids = ['queued', 'active', 'cancelled', 'failed', 'goal']
  attention.observe(
    ids.map((id) => (id === 'goal' ? row(id, 'idle', { thread_goal: goal }) : row(id))),
    null,
  )
  attention.observe(
    ids.map((id) =>
      row(id, 'idle', id === 'goal' ? { thread_goal: { ...goal, status: 'complete' } } : {}),
    ),
    null,
  )
  settle('queued', 'completed', { queued_messages: [{} as any] })
  settle('active', 'completed', { thread_goal: goal })
  settle('cancelled', 'interrupted')
  settle('failed', 'failed', { thread_goal: goal })
  settle('goal', 'completed', { thread_goal: { ...goal, status: 'complete' } })
  await flush()
  expect(pages.map((p) => p.key)).toEqual(['failed'])
  attention.dismiss(pages[0])
  expect(pages.map((p) => p.key)).toEqual(['failed', 'goal'])
})

test('selection, archive and clearing Rush during a read cannot resurrect attention', async () => {
  for (const reason of ['selection', 'archive', 'clear']) {
    const { attention, row, pages, settle } = fixture()
    attention.observe([row('a')], null)
    const target = row('a', 'idle')
    attention.observe([target], null)
    attention.observe(
      [
        {
          ...target,
          enabled: reason !== 'clear',
          task: { ...target.task, archived_at: reason === 'archive' ? 1 : null },
        },
      ],
      reason === 'selection' ? 'a' : null,
    )
    settle('a')
    await flush()
    expect(pages).toHaveLength(0)
  }
})

test('a Rush task view borrows one daemon subscription and restores the latest covered selection', async () => {
  const events: string[] = []
  const client = {
    connected: true,
    runtimeEventsEnabled: true,
    taskViewsAvailable: true,
    transcriptWindowsAvailable: true,
    subscribe() {
      return () => {}
    },
    async request(command: any, id: string) {
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'setTaskView') events.push((command.detail ? 'open ' : 'release ') + id)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const base = createLiveRuntimeStore(() => {})
  const modal = createLiveRuntimeStore(() => {})
  const task = (id: string) => ({ ...newTask('project'), id })
  try {
    await base.open(client, task('a'))
    const restore = base.park(client)
    await modal.open(client, task('b'))
    await base.open(client, task('c'))
    expect(events).toEqual(['open a', 'release a', 'open b'])
    modal.clear()
    restore()
    await flush()
    expect(events).toEqual(['open a', 'release a', 'open b', 'release b', 'open c'])
    const close = base.park(client)
    base.clear()
    close()
    await flush()
    expect(events.at(-1)).toBe('release c')
  } finally {
    base.clear()
    modal.clear()
  }
})

test('Rush replies keep the local draft receipt scoped to the overlay task', async () => {
  const task = newTask('project')
  const recorded: string[][] = []
  let messageId: string | undefined
  const client = {
    connected: true,
    async request(command: any) {
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return { type: 'taskState', projects: [{ id: 'project', path: '/fixture' }] }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'promptWithConfiguration') messageId = command.messageId
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const actions = remoteComposerActions(
    client,
    () => true,
    async () => {},
    () => {},
    async () => [],
    null,
    false,
    null,
    (id, receipt) => recorded.push([id, receipt]),
  )
  const sent = await actions.send(task, 'reply', [], false)
  expect(sent).toBeTruthy()
  expect(sent).toEqual(messageId)
  expect(recorded).toEqual([[task.id, messageId]])
})
