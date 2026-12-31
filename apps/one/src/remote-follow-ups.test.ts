import { afterEach, beforeEach, expect, test } from 'bun:test'
import type { AgentSession, QueuedMessage, ResponsePayload, WakuClient } from '@waku/client'
import { createFollowUpStore } from './follow-up-store'
import { createSteerDeliveryLedger } from './steer-delivery-ledger'
import { createSteerPreviewIndex } from './steer-preview-index'
import { newTask } from './new-task'
import { createRemoteDaemons } from './remote-daemons'
import { createDesktopWorkspaceCatalogs } from './desktop-workspace-catalogs'
import { remoteComposerActions } from './remote-composer'

const priorStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
beforeEach(() => {
  const values = new Map<string, string>()
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    value: {
      get length() {
        return values.size
      },
      key: (index: number) => [...values.keys()][index] ?? null,
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
      removeItem: (key: string) => values.delete(key),
    },
  })
})
afterEach(() => {
  if (priorStorage) Object.defineProperty(globalThis, 'localStorage', priorStorage)
  else Reflect.deleteProperty(globalThis, 'localStorage')
})

test('remote follow-ups drain on their original host after leaving the task', async () => {
  let working = true
  let queued: QueuedMessage | undefined
  const sent: string[] = []
  const task = () =>
    ({
      id: 'same',
      project_id: 'project',
      provider: 'codex',
      runtime_mode: 'full-access',
      status: working ? 'working' : 'idle',
      updated_at: working ? 1 : 2,
      messages: [],
      turns: [{ id: 'turn', status: working ? 'running' : 'completed', checkpoint: {} }],
      queued_messages: queued ? [queued] : [],
    }) as unknown as AgentSession
  const remotes = createRemoteDaemons(async ({ id }) => {
    const catalog = () =>
      ({
        type: 'taskState',
        projects: [{ id: 'project', path: '/repo' }],
        sessions: [task()],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>
    return {
      client: {
        connected: true,
        async request(command: { type: string; message?: QueuedMessage }) {
          if (command.type === 'hydrateSession') return { type: 'session', session: task() }
          if (command.type === 'loadTaskState') return catalog()
          if (command.type === 'setDesktopQueuedPrompt') queued = command.message
          if (command.type === 'attachSession')
            return { type: 'sessionRuntime', runtimeId: 'runtime' }
          if (command.type === 'promptWithConfiguration') {
            sent.push(id)
            queued = undefined
          }
          return { type: 'ack' }
        },
      } as unknown as WakuClient,
      load: async () => catalog(),
      close() {},
      subscribe: () => () => {},
    }
  })
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts(
    ['a', 'b'].map((id) => ({
      id,
      name: id,
      transport: { kind: 'ssh' as const, destination: id },
    })),
  )
  await remotes.connect('a')
  await remotes.connect('b')
  await new Promise((resolve) => setTimeout(resolve, 0))
  const queue = catalogs.followUps.watch('a', remotes.identityFor('a')!, 'same')!
  await new Promise((resolve) => setTimeout(resolve, 0))
  const composer = remoteComposerActions(
    remotes.clientFor('a'),
    () => true,
    async () => {},
    () => {},
    async () => [],
    queue,
  )
  await composer.send(task(), 'next', [], false)
  expect(queued?.content).toBe('next')
  expect(sent).toEqual([])
  catalogs.selection.clear()
  working = false
  await remotes.connect('a')
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(sent).toEqual(['a'])
  expect(catalogs.selection.state.sessionId).toBeNull()
  catalogs.dispose()
  await remotes.stop()
})

test('startup discovers unopened durable queues one window at a time and ignores retired hosts', async () => {
  const reads: string[] = []
  const hydrated: string[] = []
  let release!: () => void
  const blocked = new Promise<void>((resolve) => {
    release = resolve
  })
  const sessions = ['empty', 'other', 'queued', 'late', 'skipped'].map((id) => ({
    id,
    status: 'working',
    updated_at: 1,
    detail_loaded: false,
  }))
  const remotes = createRemoteDaemons(async () => ({
    client: {
      connected: true,
      transcriptWindowsAvailable: true,
      async request(command: {
        type: string
        request: { sessionId: string; maxEntries: number; deferNavigation: boolean }
        sessionId: string
      }) {
        if (command.type === 'hydrateSession') {
          hydrated.push(command.sessionId)
          return {
            type: 'session',
            session: {
              id: command.sessionId,
              status: 'working',
              messages: [],
              turns: [],
              queued_messages: [],
            },
          }
        }
        const { sessionId, maxEntries, deferNavigation } = command.request
        reads.push(sessionId + ':' + maxEntries + ':' + deferNavigation)
        if (sessionId === 'late') await blocked
        return {
          type: 'transcriptWindow',
          window: {
            sessionId,
            queuedMessages:
              sessionId === 'empty'
                ? []
                : [
                    {
                      durable: true,
                      source: sessionId === 'other' ? 'agent' : 'user',
                    },
                  ],
          },
        }
      },
    } as unknown as WakuClient,
    load: async () =>
      ({ type: 'taskState', sessions, projects: [] }) as unknown as Extract<
        ResponsePayload,
        { type: 'taskState' }
      >,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([
    { id: 'host', name: 'Remote', transport: { kind: 'ssh', destination: 'host' } },
  ])
  await remotes.connect('host')
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(reads).toEqual(['empty:1:true', 'other:1:true', 'queued:1:true', 'late:1:true'])
  expect(hydrated).toEqual(['queued'])
  remotes.setHosts([])
  release()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(hydrated).toEqual(['queued'])
  expect(reads).toHaveLength(4)
  catalogs.dispose()
  await remotes.stop()
})

test.each(['error', 'wrong-task', 'unexpected-reply'])(
  'a %s background queue read is retried on a later catalog refresh',
  async (failure) => {
    let reads = 0
    const task = { id: 'retry', status: 'working', updated_at: 1, detail_loaded: false }
    const catalog = () =>
      ({ type: 'taskState', sessions: [task], projects: [] }) as unknown as Extract<
        ResponsePayload,
        { type: 'taskState' }
      >
    const remotes = createRemoteDaemons(async () => ({
      client: {
        connected: true,
        transcriptWindowsAvailable: true,
        async request(command: { type: string }) {
          if (command.type === 'readTranscriptWindow') {
            reads++
            if (reads === 1) {
              if (failure === 'error') throw Error('temporary')
              if (failure === 'wrong-task')
                return {
                  type: 'transcriptWindow',
                  window: { sessionId: 'other', queuedMessages: [] },
                }
              return { type: 'ack' }
            }
            return { type: 'transcriptWindow', window: { sessionId: 'retry', queuedMessages: [] } }
          }
          if (command.type === 'hydrateSession')
            return {
              type: 'session',
              session: { ...task, messages: [], turns: [], queued_messages: [] },
            }
          return { type: 'ack' }
        },
      } as unknown as WakuClient,
      load: async () => catalog(),
      close() {},
      subscribe: () => () => {},
    }))
    const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
    remotes.setHosts([
      { id: 'host', name: 'host', transport: { kind: 'ssh', destination: 'host' } },
    ])
    await remotes.connect('host')
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(reads).toBe(1)
    await remotes.connect('host')
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(reads).toBe(2)
    catalogs.dispose()
    await remotes.stop()
  },
)

test('a failed discovery retries if the catalog changed while the read was pending', async () => {
  let release!: () => void
  let started!: () => void
  const blocked = new Promise<void>((resolve) => { release = resolve })
  const reading = new Promise<void>((resolve) => { started = resolve })
  let reads = 0
  const remotes = createRemoteDaemons(async () => ({
    client: {
      connected: true,
      transcriptWindowsAvailable: true,
      async request(command: { type: string }) {
        if (command.type !== 'readTranscriptWindow') return { type: 'ack' }
        reads++
        if (reads === 1) {
          started()
          await blocked
          throw new Error('temporary')
        }
        return { type: 'transcriptWindow', window: { sessionId: 'task', queuedMessages: [] } }
      },
    } as unknown as WakuClient,
    load: async () => ({
      type: 'taskState', projects: [], sessions: [{ id: 'task', status: 'working' }],
    }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([{ id: 'host', name: 'host', transport: { kind: 'ssh', destination: 'host' } }])
  await remotes.connect('host')
  await reading
  await remotes.connect('host')
  release()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(reads).toBe(2)
  catalogs.dispose()
  await remotes.stop()
})

test('new remote tasks are scanned after the initial discovery without rescanning known tasks', async () => {
  const reads: string[] = []
  let release!: () => void
  const blocked = new Promise<void>((resolve) => {
    release = resolve
  })
  const sessions = [{ id: 'first', status: 'working', updated_at: 1, detail_loaded: false }]
  const remotes = createRemoteDaemons(async () => ({
    client: {
      connected: true,
      transcriptWindowsAvailable: true,
      async request(command: { type: string; request: { sessionId: string } }) {
        if (command.type === 'readTranscriptWindow') {
          reads.push(command.request.sessionId)
          if (command.request.sessionId === 'first') await blocked
          return {
            type: 'transcriptWindow',
            window: { sessionId: command.request.sessionId, queuedMessages: [] },
          }
        }
        return { type: 'ack' }
      },
    } as unknown as WakuClient,
    load: async () =>
      ({ type: 'taskState', sessions: [...sessions], projects: [] }) as unknown as Extract<
        ResponsePayload,
        { type: 'taskState' }
      >,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([{ id: 'host', name: 'host', transport: { kind: 'ssh', destination: 'host' } }])
  await remotes.connect('host')
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(reads).toEqual(['first'])
  sessions.push({ id: 'second', status: 'working', updated_at: 1, detail_loaded: false })
  await remotes.connect('host')
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(reads).toEqual(['first'])
  release()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(reads).toEqual(['first', 'second'])
  catalogs.dispose()
  await remotes.stop()
})

test('a background queue read is discarded if the task becomes private before it returns', async () => {
  let release!: () => void
  const blocked = new Promise<void>((resolve) => {
    release = resolve
  })
  let privateTask = false
  const hydrated: string[] = []
  const remotes = createRemoteDaemons(async () => ({
    client: {
      connected: true,
      transcriptWindowsAvailable: true,
      async request(command: { type: string; sessionId: string }) {
        if (command.type === 'readTranscriptWindow') {
          await blocked
          return {
            type: 'transcriptWindow',
            window: { sessionId: 'task', queuedMessages: [{ durable: true, source: 'user' }] },
          }
        }
        if (command.type === 'hydrateSession') hydrated.push(command.sessionId)
        return { type: 'ack' }
      },
    } as unknown as WakuClient,
    load: async () =>
      ({
        type: 'taskState',
        sessions: [{ id: 'task', status: 'working', updated_at: 1, incognito: privateTask }],
        projects: [],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([{ id: 'host', name: 'host', transport: { kind: 'ssh', destination: 'host' } }])
  await remotes.connect('host')
  privateTask = true
  await remotes.connect('host')
  // Temporary-task continuity independently hydrates private tasks. A stale
  // queue discovery must not cause an additional hydration after it returns.
  await new Promise((resolve) => setTimeout(resolve, 0))
  const continuityReads = hydrated.length
  expect(continuityReads).toBeGreaterThan(0)
  release()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(hydrated.length).toBe(continuityReads)
  catalogs.dispose()
  await remotes.stop()
})

test('a previously empty task is rescanned when its runtime status changes', async () => {
  const reads: string[] = []
  let status = 'working'
  const remotes = createRemoteDaemons(async () => ({
    client: {
      connected: true,
      transcriptWindowsAvailable: true,
      async request(command: { type: string; request: { sessionId: string } }) {
        if (command.type === 'readTranscriptWindow') {
          reads.push(command.request.sessionId)
          return {
            type: 'transcriptWindow',
            window: { sessionId: command.request.sessionId, queuedMessages: [] },
          }
        }
        return { type: 'ack' }
      },
    } as unknown as WakuClient,
    load: async () =>
      ({
        type: 'taskState',
        sessions: [{ id: 'task', status, updated_at: 1 }],
        projects: [],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([{ id: 'host', name: 'host', transport: { kind: 'ssh', destination: 'host' } }])
  await remotes.connect('host')
  await new Promise((resolve) => setTimeout(resolve, 0))
  await remotes.connect('host')
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(reads).toEqual(['task'])
  status = 'idle'
  await remotes.connect('host')
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(reads).toEqual(['task', 'task'])
  catalogs.dispose()
  await remotes.stop()
})

test('a delayed queue window from before reconnect cannot affect a new scan on the same client', async () => {
  let release!: () => void
  const blocked = new Promise<void>((resolve) => {
    release = resolve
  })
  let disconnected = () => {}
  let reads = 0
  const hydrated: string[] = []
  const client = {
    connected: true,
    transcriptWindowsAvailable: true,
    async request(command: { type: string; sessionId: string }) {
      if (command.type === 'readTranscriptWindow') {
        reads++
        if (reads === 1) {
          await blocked
          return {
            type: 'transcriptWindow',
            window: { sessionId: 'task', queuedMessages: [{ durable: true, source: 'user' }] },
          }
        }
        return { type: 'transcriptWindow', window: { sessionId: 'task', queuedMessages: [] } }
      }
      if (command.type === 'hydrateSession') hydrated.push(command.sessionId)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const remotes = createRemoteDaemons(async () => ({
    client,
    load: async () =>
      ({
        type: 'taskState',
        sessions: [{ id: 'task', status: 'working' }],
        projects: [],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
    close() {},
    subscribe(_change, onDisconnect) {
      disconnected = onDisconnect
      return () => {}
    },
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([{ id: 'host', name: 'host', transport: { kind: 'ssh', destination: 'host' } }])
  await remotes.connect('host')
  await new Promise((resolve) => setTimeout(resolve, 0))
  disconnected()
  await remotes.connect('host')
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(reads).toBe(2)
  release()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(hydrated).toEqual([])
  catalogs.dispose()
  await remotes.stop()
})

test.each([false, true])('startup fences a saved rewind for task privacy %s', async (incognito) => {
  const calls: string[] = []
  const queued = { id: 'queued', content: 'next', durable: true, source: 'user', hidden: false }
  const task = {
    id: 'task',
    project_id: 'project',
    status: 'idle',
    provider: 'codex',
    updated_at: 1,
    incognito,
    queued_messages: [queued],
    messages: [],
    turns: [],
  }
  const client = {
    connected: true,
    transcriptWindowsAvailable: true,
    async request(command: { type: string }) {
      calls.push(command.type)
      if (command.type === 'readTranscriptWindow')
        return { type: 'transcriptWindow', window: { sessionId: 'task', queuedMessages: [queued] } }
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: null }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const remotes = createRemoteDaemons(async () => ({
    client,
    load: async () =>
      ({
        type: 'taskState',
        projects: [{ id: 'project', path: '/repo' }],
        sessions: [task],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([{ id: 'host', name: 'host', transport: { kind: 'ssh', destination: 'host' } }])
  const identity = remotes.identityFor('host')!
  const transport = await remotes.terminalScopeFor('host', identity)
  const scope = JSON.stringify(['remote', transport])
  localStorage.setItem(
    'goddard.one.rewind.v1:' + encodeURIComponent(scope) + ':task',
    JSON.stringify({
      version: 1,
      target: {
        taskId: 'task',
        messageId: 'message',
        turnId: 'turn',
        turnCount: 1,
        historyGeneration: 0,
        cwd: '/repo',
      },
      prompt: 'edited',
      attachments: [],
      phase: 'rewound',
    }),
  )
  await remotes.connect('host')
  await new Promise((resolve) => setTimeout(resolve, 0))
  const queue = catalogs.followUps.watch('host', identity, 'task')!
  expect(queue.allowsComposerSend('task', client)).toBe(false)
  expect(calls).not.toContain('promptWithConfiguration')
  catalogs.dispose()
  await remotes.stop()
})

test('remote queue waits for recovery storage and resumes after it becomes readable', async () => {
  const client = {
    connected: true,
    transcriptWindowsAvailable: true,
    async request(command: { type: string }) {
      if (command.type === 'readTranscriptWindow')
        return { type: 'transcriptWindow', window: { sessionId: 'task', queuedMessages: [] } }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const remotes = createRemoteDaemons(async () => ({
    client,
    load: async () =>
      ({
        type: 'taskState',
        projects: [{ id: 'project', path: '/repo' }],
        sessions: [{ id: 'task', project_id: 'project', status: 'idle' }],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([{ id: 'host', name: 'host', transport: { kind: 'ssh', destination: 'host' } }])
  const original = localStorage.getItem
  localStorage.getItem = () => {
    throw new Error('storage unavailable')
  }
  try {
    await remotes.connect('host')
    await new Promise((resolve) => setTimeout(resolve, 0))
    const queue = catalogs.followUps.watch('host', remotes.identityFor('host')!, 'task')!
    expect(queue.allowsComposerSend('task', client)).toBe(false)
    localStorage.getItem = original
    await remotes.connect('host')
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(queue.allowsComposerSend('task', client)).toBe(true)
  } finally {
    localStorage.getItem = original
    catalogs.dispose()
    await remotes.stop()
  }
})

test('remote queue does not dispatch while its recovery scope is being resolved', async () => {
  let release!: (scope: string | null) => void
  const waiting = new Promise<string | null>((resolve) => {
    release = resolve
  })
  const client = {
    connected: true,
    request: async () => ({ type: 'ack' }),
  } as unknown as WakuClient
  const remotes = createRemoteDaemons(async () => ({
    client,
    load: async () =>
      ({
        type: 'taskState',
        projects: [{ id: 'project', path: '/repo' }],
        sessions: [{ id: 'task', project_id: 'project', status: 'idle' }],
      }) as unknown as Extract<ResponsePayload, { type: 'taskState' }>,
    close() {},
    subscribe: () => () => {},
  }))
  remotes.terminalScopeFor = () => waiting
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  remotes.setHosts([{ id: 'host', name: 'host', transport: { kind: 'ssh', destination: 'host' } }])
  try {
    await remotes.connect('host')
    const queue = catalogs.followUps.watch('host', remotes.identityFor('host')!, 'task')!
    expect(queue.allowsComposerSend('task', client)).toBe(false)
    release('host-scope')
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(queue.allowsComposerSend('task', client)).toBe(true)
  } finally {
    catalogs.dispose()
    await remotes.stop()
  }
})

test('steer previews and delivery warnings stay on the original transport after a host edit', async () => {
  const task = {
    ...newTask('project'),
    status: 'working',
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as AgentSession
  let saved: QueuedMessage | undefined
  let attempts = 0
  const remotes = createRemoteDaemons(async () => ({
    client: {
      connected: true,
      subscribe: () => () => {},
      async request(command: { type: string; message?: QueuedMessage }) {
        if (command.type === 'hydrateSession')
          return { type: 'session', session: { ...task, queued_messages: saved ? [saved] : [] } }
        if (command.type === 'setDesktopQueuedPrompt') saved = command.message
        if (command.type === 'attachSession')
          return { type: 'sessionRuntime', runtimeId: 'runtime', supportsSteer: true }
        if (command.type === 'steer') {
          attempts++
          throw new Error('lost acknowledgement')
        }
        return { type: 'ack' }
      },
    } as unknown as WakuClient,
    load: async () => ({ type: 'taskState', sessions: [task], projects: [] }) as Extract<ResponsePayload, { type: 'taskState' }>,
    close() {},
    subscribe: () => () => {},
  }))
  const catalogs = createDesktopWorkspaceCatalogs(remotes, () => null)
  const open = async (destination: string) => {
    remotes.setHosts([{ id: 'host', name: 'Remote', transport: { kind: 'ssh', destination } }])
    await remotes.connect('host')
    const identity = remotes.identityFor('host')!
    const queue = await catalogs.followUps.watchReady('host', identity, task.id)
    await Bun.sleep(0)
    return queue!
  }
  try {
    const original = await open('original.example')
    const id = await original.enqueueSteer(task, 'review the patch')
    await Bun.sleep(0)
    const scope = await remotes.terminalScopeFor('host', remotes.identityFor('host')!)
    const key = JSON.stringify(['remote', scope])
    expect(createSteerDeliveryLedger(key).has(task.id, id)).toBe(true)
    expect(createSteerPreviewIndex(key).ids(task.id).has(id)).toBe(true)
    // A restored copy can have identical task and message IDs at both destinations.
    const replacement = await open('replacement.example')
    expect(replacement.queues[task.id]?.[0]?.id).toBe(id)
    expect(replacement.errors[task.id]).toBeUndefined()
    expect(replacement.previews[task.id]).toEqual([])
    const reopened = await open('original.example')
    expect(reopened.errors[task.id]).toContain('could not be confirmed')
    expect(reopened.previews[task.id]?.[0]?.id).toBe(id)
    expect(attempts).toBe(1)
  } finally {
    catalogs.dispose()
    await remotes.stop()
  }
})

test('legacy host receipts prevent replay only for matching queued prompts and stay read-only', () => {
  const host = JSON.stringify(['remote', 'host'])
  const legacy = createSteerDeliveryLedger(host)
  legacy.add('task', 'first')
  legacy.add('task', 'absent')
  const ledger = createSteerDeliveryLedger(JSON.stringify(['remote', 'transport']), host)
  expect([...ledger.ids('task', new Set(['first', 'other']))]).toEqual(['first'])
  expect(ledger.has('task', 'first')).toBe(true)
  expect(ledger.has('other', 'first')).toBe(false)
  expect(ledger.has('task', 'other')).toBe(false)
  ledger.remove('task', 'first')
  expect([...createSteerDeliveryLedger(host).ids('task')]).toEqual(['first', 'absent'])
})

test('an older host receipt still prevents automatic dispatch of its exact queued prompt', async () => {
  const task = {
    ...newTask('project'),
    status: 'idle',
    turns: [{ id: 'turn', status: 'completed' }],
    queued_messages: [{ id: 'prompt', content: 'check first', durable: true, created_at: 1 }],
  } as AgentSession
  const prior = JSON.stringify(['remote', 'host'])
  createSteerDeliveryLedger(prior).add(task.id, 'prompt')
  let scope: string | null = null
  let dispatches = 0
  const queue = createFollowUpStore(
    () => {}, async () => {}, async () => { dispatches++ },
    { hostId: 'host', scope: () => scope },
  )
  const client = {
    connected: true,
    request: async () => ({ type: 'session', session: task }),
  } as unknown as WakuClient
  expect(() => queue.setClient(client)).toThrow('scope')
  scope = JSON.stringify(['remote', 'original'])
  queue.setClient(client)
  await queue.refresh(task.id)
  expect(dispatches).toBe(0)
  expect(queue.errors[task.id]).toContain('could not be confirmed')
  queue.setClient(null)
  scope = JSON.stringify(['remote', 'replacement'])
  expect(() => queue.setClient(client)).toThrow('scope')
  expect(queue.allowsComposerSend(task.id, client)).toBe(false)
})
