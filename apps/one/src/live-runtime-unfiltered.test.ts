import { expect, test } from 'bun:test'
import type { AgentSession, SequencedEvent, WakuClient } from '@waku/client'
import { bindAttention, createLiveRuntimeStore } from './live-runtime-store'
import { snapshot } from 'onyxia/valtio'
import { finishInputDraft, readInputDraft, saveInputDraft, type InputDraft } from './input-draft'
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
      if (['respond', 'respondUserInput', 'cancelUserInput', 'clarifyUserInput'].includes(command.type)) {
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
  // Provider request IDs can be reused before an earlier reply is acknowledged.
  const permission = (sequence: number, title: string) => listener({
    ...event(sequence, ''),
    event: { kind: 'permission', payload: { requestId: 'same', title } },
  })
  permission(10, 'First')
  const first = bindAttention(live, () => true)
  const originalRevision = live.permissionRevision
  const answering = first.respondPermission('same', 'deny')
  permission(11, 'Second')
  await answering
  expect(live.permission?.title).toBe('Second')
  expect(live.permissionRevision).toBeGreaterThan(originalRevision)
  await expect(first.respondPermission('same', 'allow')).rejects.toThrow('no longer active')
  expect(replies).toHaveLength(2)
  const input = (sequence: number, question: string) => listener({
    ...event(sequence, ''),
    event: {
      kind: 'userInputRequested',
      payload: { requestId: 'agent-ask-same', questions: [{ id: 'q', question }] },
    },
  })
  input(12, 'First')
  const stale = bindAttention(live, () => true)
  const submitting = stale.respondUserInput('agent-ask-same', [{ questionId: 'q', answers: ['yes'] }])
  input(13, 'Second')
  await submitting
  expect(live.userInput?.questions[0]?.question).toBe('Second')
  const clarifying = live.clarifyUserInput('agent-ask-same', 'More details?')
  input(14, 'Third')
  await clarifying
  expect(live.userInput?.questions[0]?.question).toBe('Third')
  const dismissing = live.dismissUserInput('agent-ask-same')
  input(15, 'Fourth')
  await dismissing
  expect(live.userInput?.questions[0]?.question).toBe('Fourth')
  await expect(stale.respondUserInput('agent-ask-same', [])).rejects.toThrow('no longer active')
  await expect(stale.clarifyUserInput('agent-ask-same', 'why?')).rejects.toThrow('no longer active')
  await expect(stale.dismissUserInput('agent-ask-same')).rejects.toThrow('no longer active')
  const departed = bindAttention(live, () => false)
  await expect(departed.respondPermission('same', 'allow')).rejects.toThrow('no longer active')
  expect(replies).toHaveLength(5)

  // The rendered snapshot owns the draft. A second client can answer the
  // question before React unmounts it, even when its replacement is identical.
  const drafts = new Map<string, InputDraft>()
  const owner = live.userInput!
  expect(snapshot(live).userInput).toBe(owner)
  const draft = { owner, index: 0, selections: {}, custom: { q: 'private draft' } }
  saveInputDraft(drafts, 'key', draft)
  expect(readInputDraft(drafts, 'key')?.custom.q).toBe('private draft')
  listener({
    ...event(16, ''),
    event: { kind: 'requestSettled', payload: { requestId: 'agent-ask-same' } },
  })
  input(17, 'Fourth')
  saveInputDraft(drafts, 'key', draft)
  expect(readInputDraft(drafts, 'key')).toBeUndefined()
  const replacement = { ...draft, owner: live.userInput!, custom: { q: 'replacement draft' } }
  saveInputDraft(drafts, 'key', replacement)
  finishInputDraft(drafts, 'key', owner)
  expect(readInputDraft(drafts, 'key')).toEqual(replacement)
  live.clear()
  expect(readInputDraft(drafts, 'key')).toEqual(replacement)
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

test('switching tasks and reopening the same runtime retires old approval callbacks', async () => {
  const live = createLiveRuntimeStore(() => {})
  const replies: string[] = []
  const client = {
    connected: true,
    runtimeEventsEnabled: true,
    taskViewsAvailable: false,
    transcriptWindowsAvailable: true,
    subscribe(sessionId: string, runtimeId: string, next: (event: SequencedEvent) => void) {
      next({
        sessionId, runtimeId, epoch: 'epoch', sequence: 1,
        event: { kind: 'permission', payload: { requestId: 'agent-archive-same' } },
      })
      return () => {}
    },
    async request(command: { type: string; request: { sessionId: string } }, taskId: string) {
      if (command.type === 'respond') {
        replies.push(taskId)
        return { type: 'ack' }
      }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'same' }
      if (command.type === 'readTranscriptWindow')
        return {
          type: 'transcriptWindow',
          window: {
            sessionId: command.request.sessionId,
            entries: [], turns: [], queuedMessages: [],
            sessionHeader: { ...newTask('project'), id: command.request.sessionId },
            eventCursor: { runtime_id: 'same', epoch: 'epoch', sequence: 1 },
          },
        }
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  async function visit(id: string) {
    await live.open(client, { ...newTask('project'), id })
    await tick()
    expect(live.daemonRequest?.requestId).toBe('agent-archive-same')
    return bindAttention(live, () => true)
  }
  try {
    const old = await visit('first')
    const other = await visit('second')
    await expect(old.respondPermission('agent-archive-same', 'archive')).rejects.toThrow('no longer active')
    const reopened = await visit('first')
    await expect(old.respondPermission('agent-archive-same', 'archive')).rejects.toThrow('no longer active')
    await expect(other.respondPermission('agent-archive-same', 'archive')).rejects.toThrow('no longer active')
    await reopened.respondPermission('agent-archive-same', 'deny')
    expect(replies).toEqual(['first'])
  } finally {
    live.clear()
  }
})
