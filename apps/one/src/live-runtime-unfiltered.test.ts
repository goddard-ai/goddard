import { expect, test } from 'bun:test'
import type { AgentSession, SequencedEvent, WakuClient } from '@waku/client'
import { createLiveRuntimeStore } from './live-runtime-store'
import { newTask } from './new-task'
import { registerMissingRuntime } from './missing-runtime'

const tick = () => new Promise((resolve) => setTimeout(resolve, 0))

test('a selected busy runtime that disappears is reported without a reconnect', async () => {
  const task = {
    ...newTask('project'), id: 'task', status: 'working',
    turns: [{ id: 'turn', turn_count: 1, status: 'running' }],
  } as AgentSession
  let runtime: string | null = 'runtime'
  let missing = 0
  const client = {
    connected: true,
    runtimeEventsEnabled: true,
    taskViewsAvailable: false,
    transcriptWindowsAvailable: true,
    subscribe: () => () => {},
    request: async (command: any) => command.type === 'attachSession'
      ? { type: 'sessionRuntime', runtimeId: runtime }
      : { type: 'transcriptWindow', window: {
          sessionId: 'task', revision: 1, entries: [], entryCount: 0,
          messageBase: 0, messageCount: 0, hasMoreBefore: false, hasMoreAfter: false,
          turns: task.turns, queuedMessages: [], sessionHeader: task,
          eventCursor: { runtime_id: 'runtime', epoch: 'epoch', sequence: 0 },
        } },
  } as unknown as WakuClient
  const unregister = registerMissingRuntime(client, (id) => { if (id === task.id) missing++ })
  const live = createLiveRuntimeStore(() => {}, 5)
  try {
    await live.open(client, task)
    await tick()
    expect(live.live?.session.status).toBe('working')
    runtime = null
    const deadline = Date.now() + 500
    while (!missing && Date.now() < deadline) await new Promise((resolve) => setTimeout(resolve, 5))
    expect(missing).toBeGreaterThan(0)
  } finally {
    live.clear()
    unregister()
  }
})

test('unfiltered runtime attaches across the bounded snapshot cursor without duplicating deltas', async () => {
  const task = {
    ...newTask('project'),
    id: 'task',
    status: 'waiting',
    turns: [{ id: 'turn', turn_count: 1, status: 'running' }],
  } as AgentSession
  let listener!: (event: SequencedEvent) => void
  let resolveWindow!: (value: unknown) => void
  const replies: unknown[] = []
  const commands: string[] = []
  const client = {
    connected: true,
    runtimeEventsEnabled: true,
    taskViewsAvailable: false,
    transcriptWindowsAvailable: true,
    subscribe(_task: string, _runtime: string, next: typeof listener) {
      listener = next
      return () => {}
    },
    request(command: any, taskId?: string, runtimeId?: string) {
      commands.push(command.type)
      if (command.type === 'respond') {
        replies.push({ command, taskId, runtimeId })
        return Promise.resolve({ type: 'ack' })
      }
      if (command.type === 'attachSession')
        return Promise.resolve({
          type: 'sessionRuntime',
          runtimeId: 'runtime',
          supportsSteer: true,
        })
      if (command.type === 'readTranscriptWindow')
        return new Promise((resolve) => {
          resolveWindow = resolve
        })
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  const live = createLiveRuntimeStore(() => {})
  await live.open(client, task)
  const event = (sequence: number, payload: string): SequencedEvent => ({
    sessionId: 'task',
    runtimeId: 'runtime',
    epoch: 'epoch',
    sequence,
    event: { kind: 'textDelta', payload },
  })
  listener({
    sessionId: 'task',
    runtimeId: 'runtime',
    epoch: 'epoch',
    sequence: 3,
    event: {
      kind: 'permission',
      payload: { requestId: 'approval', title: 'Approve', options: [] },
    },
  })
  listener({
    ...event(4, ''),
    event: {
      kind: 'permission',
      payload: {
        requestId: 'agent-archive-1',
        title: 'Archive task?',
        options: [
          { id: 'archive', label: 'Archive', allow: true },
          { id: 'deny', label: 'Deny', allow: false },
        ],
      },
    },
  })
  listener(event(5, 'already included'))
  listener(event(6, ' world'))
  resolveWindow({
    type: 'transcriptWindow',
    window: {
      sessionId: 'task',
      revision: 1,
      entries: [
        {
          seq: 1,
          afterMessage: 0,
          turnId: 'turn',
          data: {
            kind: 'message',
            message: {
              id: 'message',
              turn_id: 'turn',
              role: 'assistant',
              content: 'hello',
              streaming: true,
            },
            payloads: [],
          },
        },
      ],
      entryCount: 1,
      messageBase: 0,
      messageCount: 1,
      hasMoreBefore: false,
      hasMoreAfter: false,
      turns: task.turns,
      queuedMessages: [],
      sessionHeader: task,
      eventCursor: { runtime_id: 'runtime', epoch: 'epoch', sequence: 5 },
    },
  })
  await tick()
  expect(live.live?.session.messages[0]?.content).toBe('hello world')
  expect(live.permission?.requestId).toBe('approval')
  expect(live.daemonRequest?.requestId).toBe('agent-archive-1')
  await live.respondPermission('agent-archive-1', 'deny')
  expect(replies).toEqual([
    {
      command: { type: 'respond', requestId: 'agent-archive-1', optionId: 'deny' },
      taskId: 'task',
      runtimeId: 'runtime',
    },
  ])
  expect(live.daemonRequest).toBeNull()
  expect(live.permission?.requestId).toBe('approval')
  await expect(live.respondPermission('agent-archive-1', 'archive')).rejects.toThrow(
    'no longer active',
  )
  // Another client can settle the provider permission while a new proposal is pinned.
  listener({
    ...event(7, ''),
    event: { kind: 'permission', payload: { requestId: 'agent-rename-2' } },
  })
  listener({
    ...event(8, ''),
    event: { kind: 'requestSettled', payload: { requestId: 'approval' } },
  })
  expect(live.permission).toBeNull()
  expect(live.daemonRequest?.requestId).toBe('agent-rename-2')
  listener({
    ...event(9, ''),
    event: { kind: 'requestSettled', payload: { requestId: 'agent-rename-2' } },
  })
  expect(live.daemonRequest).toBeNull()
  expect(replies).toHaveLength(1)
  expect(live.supportsSteer).toBe(true)
  expect(commands.filter((command) => command === 'setTaskView')).toHaveLength(0)
  live.clear()
})

test('unfiltered runtime never guesses a missing snapshot cursor', async () => {
  const task = { ...newTask('project'), id: 'task', status: 'working' } as AgentSession
  const client = {
    connected: true,
    runtimeEventsEnabled: true,
    taskViewsAvailable: false,
    transcriptWindowsAvailable: true,
    subscribe: () => () => {},
    request: async (command: any) =>
      command.type === 'attachSession'
        ? { type: 'sessionRuntime', runtimeId: 'runtime' }
        : {
            type: 'transcriptWindow',
            window: {
              sessionId: 'task',
              entries: [],
              turns: [],
              queuedMessages: [],
              eventCursor: null,
            },
          },
  } as unknown as WakuClient
  const live = createLiveRuntimeStore(() => {})
  await live.open(client, task)
  await tick()
  expect(live.live).toBeNull()
  expect(live.error).toContain('no matching runtime cursor')
  live.clear()
})

test('a historical control is not restored when the snapshot is no longer waiting', async () => {
  const task = {
    ...newTask('project'),
    id: 'task',
    status: 'working',
    turns: [{ id: 'turn', turn_count: 1, status: 'running' }],
  } as AgentSession
  const client = {
    connected: true,
    runtimeEventsEnabled: true,
    taskViewsAvailable: false,
    transcriptWindowsAvailable: true,
    subscribe(_task: string, _runtime: string, next: (event: SequencedEvent) => void) {
      next({
        sessionId: 'task',
        runtimeId: 'runtime',
        epoch: 'epoch',
        sequence: 3,
        event: { kind: 'permission', payload: { requestId: 'old' } },
      })
      return () => {}
    },
    request: async (command: any) =>
      command.type === 'attachSession'
        ? { type: 'sessionRuntime', runtimeId: 'runtime' }
        : {
            type: 'transcriptWindow',
            window: {
              sessionId: 'task',
              entries: [],
              turns: task.turns,
              queuedMessages: [],
              sessionHeader: task,
              eventCursor: { runtime_id: 'runtime', epoch: 'epoch', sequence: 5 },
            },
          },
  } as unknown as WakuClient
  const live = createLiveRuntimeStore(() => {})
  await live.open(client, task)
  await tick()
  expect(live.permission).toBeNull()
  live.clear()
})

test('a daemon-owned permission can outlive the turn in an idle snapshot', async () => {
  const task = { ...newTask('project'), id: 'task', status: 'idle' } as AgentSession
  const client = {
    connected: true,
    runtimeEventsEnabled: true,
    taskViewsAvailable: false,
    transcriptWindowsAvailable: true,
    subscribe(_task: string, _runtime: string, next: (event: SequencedEvent) => void) {
      next({
        sessionId: 'task',
        runtimeId: 'runtime',
        epoch: 'epoch',
        sequence: 3,
        event: { kind: 'permission', payload: { requestId: 'agent-rename-123' } },
      })
      return () => {}
    },
    request: async (command: any) =>
      command.type === 'attachSession'
        ? { type: 'sessionRuntime', runtimeId: 'runtime' }
        : {
            type: 'transcriptWindow',
            window: {
              sessionId: 'task',
              entries: [],
              turns: [],
              queuedMessages: [],
              sessionHeader: task,
              eventCursor: { runtime_id: 'runtime', epoch: 'epoch', sequence: 5 },
            },
          },
  } as unknown as WakuClient
  const live = createLiveRuntimeStore(() => {})
  await live.open(client, task)
  await tick()
  expect(live.daemonRequest?.requestId).toBe('agent-rename-123')
  live.clear()
})

test('a retired unfiltered runtime cannot install a late transcript snapshot', async () => {
  const task = { ...newTask('project'), id: 'task', status: 'working' } as AgentSession
  let attaches = 0
  let resolveWindow!: (value: unknown) => void
  const client = {
    connected: true,
    runtimeEventsEnabled: true,
    taskViewsAvailable: false,
    transcriptWindowsAvailable: true,
    subscribe: () => () => {},
    request(command: any) {
      if (command.type === 'attachSession')
        return Promise.resolve({
          type: 'sessionRuntime',
          runtimeId: ++attaches === 1 ? 'runtime' : null,
        })
      return new Promise((resolve) => {
        resolveWindow = resolve
      })
    },
  } as unknown as WakuClient
  const live = createLiveRuntimeStore(() => {})
  await live.open(client, task)
  resolveWindow({
    type: 'transcriptWindow',
    window: {
      sessionId: 'task',
      entries: [],
      turns: [],
      queuedMessages: [],
      eventCursor: { runtime_id: 'runtime', epoch: 'epoch', sequence: 5 },
    },
  })
  await tick()
  expect(live.live).toBeNull()
  expect(live.runtimeId).toBeNull()
  live.clear()
})
