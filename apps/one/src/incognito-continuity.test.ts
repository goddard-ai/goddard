import { expect, test } from 'bun:test'
import type { AgentSession, ResponsePayload, WakuClient } from '@waku/client'
import {
  createIncognitoContinuity,
  noteIncognitoActivity,
} from './incognito-continuity'
import { stopTaskRecovery } from './recovery-stop'
import { newTask } from './new-task'
import { reportMissingRuntime } from './missing-runtime'

type Catalog = Extract<ResponsePayload, { type: 'taskState' }>
const task = (id: string) =>
  ({
    ...newTask('project'),
    id,
    incognito: true,
    detail_loaded: undefined,
    messages: [{ id: 'message', content: 'private' }],
  }) as unknown as AgentSession
const catalog = (sessions: AgentSession[], project = true) =>
  ({
    type: 'taskState',
    sessions,
    projects: project ? [{ id: 'project', path: '/work' }] : [],
    defaultCwd: '',
    projectlessRoot: null,
  }) as unknown as Catalog
const tick = () => new Promise((resolve) => setTimeout(resolve, 0))

test('a missing private runtime on the same connection settles only the checked turn in memory', async () => {
  const running = {
    ...task('private'), status: 'working', history_generation: 2, metadata_revision: 3,
    turns: [{ id: 'turn', status: 'running', provider_turn_started: false }],
  } as unknown as AgentSession
  const settled = { ...running, status: 'idle', turns: [{ ...running.turns[0]!, status: 'interrupted' }] }
  const commands: string[] = []
  const client = {
    connected: true,
    request: async (command: any) => {
      commands.push(command.type)
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: null }
      if (command.type === 'hydrateSession') return { type: 'session', session: running }
      if (command.type === 'settleLostTurn') return { type: 'session', session: settled }
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  const continuity = createIncognitoContinuity({ schedule: () => () => {} }, 0)
  try {
    await continuity.reconcile(client, catalog([running]), false, () => true)
    await tick()
    reportMissingRuntime(client, 'private')
    const deadline = Date.now() + 500
    while (!commands.includes('settleLostTurn') && Date.now() < deadline) await tick()
    expect(commands.filter((command) => command === 'attachSession')).toHaveLength(4)
    expect(commands.filter((command) => command === 'settleLostTurn')).toHaveLength(1)
    expect(commands).not.toContain('saveTaskState')
    expect(commands).not.toContain('resumeLostTurnPrompt')
  } finally {
    continuity.disconnect()
  }
})

test('background private runtime checks ignore tasks whose privacy changed', async () => {
  const running = {
    ...task('private'), status: 'working',
    turns: [{ id: 'turn', status: 'running', provider_turn_started: false }],
  } as unknown as AgentSession
  let hydrateCount = 0
  let settles = 0
  const client = {
    connected: true,
    request: async (command: any) => {
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: null }
      if (command.type === 'hydrateSession')
        return { type: 'session', session: ++hydrateCount === 1 ? running : { ...running, incognito: false } }
      if (command.type === 'settleLostTurn') { settles++; return { type: 'ack' } }
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  const continuity = createIncognitoContinuity({ schedule: () => () => {} }, 0, 5)
  try {
    await continuity.reconcile(client, catalog([running]), false, () => true)
    const deadline = Date.now() + 500
    while (hydrateCount < 2 && Date.now() < deadline) await tick()
    expect(hydrateCount).toBeGreaterThan(1)
    expect(settles).toBe(0)
  } finally {
    continuity.disconnect()
  }
})

test('Stop during same-connection private runtime detection prevents continuation', async () => {
  const running = {
    ...task('private'), status: 'working', provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as unknown as AgentSession
  let finish!: (value: unknown) => void
  const commands: any[] = []
  let attachments = 0
  const client = {
    connected: true,
    request: async (command: any) => {
      commands.push(command)
      if (command.type === 'hydrateSession') return { type: 'session', session: running }
      if (command.type === 'attachSession') {
        if (++attachments === 1) return await new Promise((resolve) => { finish = resolve })
        return { type: 'sessionRuntime', runtimeId: null }
      }
      if (command.type === 'settleLostTurn') return { type: 'session', session: { ...running, status: 'idle' } }
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  const continuity = createIncognitoContinuity({ schedule: () => () => {} }, 0)
  try {
    await continuity.reconcile(client, catalog([running]), false, () => true)
    await tick()
    reportMissingRuntime(client, 'private')
    expect(stopTaskRecovery(client, 'private')).toBe(true)
    finish({ type: 'sessionRuntime', runtimeId: null })
    const deadline = Date.now() + 500
    while (!commands.some((command) => command.type === 'settleLostTurn') && Date.now() < deadline) await tick()
    expect(commands.find((command) => command.type === 'settleLostTurn')?.resumePlanned).toBeUndefined()
    expect(commands.some((command) => command.type === 'resumeLostTurnPrompt')).toBe(false)
  } finally {
    continuity.disconnect()
  }
})

test('restores a fully hydrated temporary task and its project on a fresh connection', async () => {
  const privateTask = task('private')
  const continuity = createIncognitoContinuity()
  const calls: any[] = []
  const client = {
    request: async (request: any) => {
      calls.push(request)
      if (request.type === 'hydrateSession')
        return { type: 'session', session: privateTask }
      if (request.type === 'saveTaskState')
        return { type: 'taskStateSaved', sessions: [privateTask] }
      if (request.type === 'loadTaskState') return catalog([privateTask])
      throw new Error(request.type)
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([privateTask]), false, () => true)
  await tick()
  const result = await continuity.reconcile(
    client,
    catalog([], false),
    true,
    () => true,
  )
  expect(result.sessions[0]?.id).toBe('private')
  const save = calls.find((call) => call.type === 'saveTaskState')
  expect(save.sessions).toEqual([privateTask])
  expect(save.projects).toEqual([{ id: 'project', path: '/work' }])
  expect(save.sessionTails).toEqual([])
})

test('ordinary catalog deletion and late hydration cannot resurrect a task', async () => {
  const privateTask = task('private')
  let resolve!: (reply: unknown) => void
  const calls: string[] = []
  const client = {
    request: (request: any) => {
      calls.push(request.type)
      if (request.type === 'hydrateSession')
        return new Promise((done) => {
          resolve = done
        })
      throw new Error('unexpected save')
    },
  } as unknown as WakuClient
  const continuity = createIncognitoContinuity()
  await continuity.reconcile(client, catalog([privateTask]), false, () => true)
  await continuity.reconcile(client, catalog([]), false, () => true)
  resolve({ type: 'session', session: privateTask })
  await tick()
  await continuity.reconcile(client, catalog([]), true, () => true)
  expect(calls).toEqual(['hydrateSession'])
})

test('never recovers a list projection or a session belonging to another owner', async () => {
  const continuity = createIncognitoContinuity()
  const skeleton = { ...task('one'), detail_loaded: false }
  const calls: string[] = []
  const client = {
    request: async (request: any) => {
      calls.push(request.type)
      return { type: 'session', session: skeleton }
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([skeleton]), false, () => true)
  await tick()
  await continuity.reconcile(client, catalog([]), true, () => true)
  const otherOwner = createIncognitoContinuity()
  await otherOwner.reconcile(client, catalog([]), true, () => true)
  expect(calls).toEqual(['hydrateSession'])
})

test('a lost restore acknowledgement retains the memory snapshot for the next connection', async () => {
  const privateTask = task('private')
  const continuity = createIncognitoContinuity()
  let saving = 0
  const client = {
    request: async (request: any) => {
      if (request.type === 'hydrateSession')
        return { type: 'session', session: privateTask }
      if (request.type === 'saveTaskState') {
        if (++saving === 1) throw new Error('connection lost')
        return { type: 'taskStateSaved', sessions: [privateTask] }
      }
      if (request.type === 'loadTaskState') return catalog([privateTask])
      throw new Error(request.type)
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([privateTask]), false, () => true)
  await tick()
  await expect(
    continuity.reconcile(client, catalog([]), true, () => true),
  ).rejects.toThrow()
  const recovered = await continuity.reconcile(
    client,
    catalog([]),
    true,
    () => true,
  )
  expect(recovered.sessions[0]?.id).toBe('private')
  expect(saving).toBe(2)
})

test('live activity refreshes the full private snapshot once per burst and stops at disconnect', async () => {
  const initial = task('private')
  const updated = { ...initial, title: 'updated after streaming' }
  const scheduled: Array<{ fire: () => void; canceled: boolean }> = []
  const clock = {
    schedule(fire: () => void, delay: number) {
      expect(delay).toBe(2000)
      const item = { fire, canceled: false }
      scheduled.push(item)
      return () => {
        item.canceled = true
      }
    },
  }
  const continuity = createIncognitoContinuity(clock)
  let source = initial
  let hydrations = 0
  let saved: AgentSession[] = []
  const client = {
    request: async (request: any) => {
      if (request.type === 'hydrateSession') {
        hydrations++
        return { type: 'session', session: source }
      }
      if (request.type === 'saveTaskState') {
        saved = request.sessions
        return { type: 'taskStateSaved', sessions: saved }
      }
      if (request.type === 'loadTaskState') return catalog(saved)
      throw new Error(request.type)
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([initial]), false, () => true)
  await tick()
  source = updated
  noteIncognitoActivity(client, initial.id)
  noteIncognitoActivity(client, initial.id)
  noteIncognitoActivity(client, 'another-task')
  expect(scheduled).toHaveLength(1)
  scheduled[0]!.fire()
  await tick()
  expect(hydrations).toBe(2)
  noteIncognitoActivity(client, initial.id)
  expect(scheduled).toHaveLength(2)
  continuity.invalidate()
  expect(scheduled[1]!.canceled).toBe(true)
  noteIncognitoActivity(client, initial.id)
  expect(scheduled).toHaveLength(2)
  await continuity.reconcile(client, catalog([]), true, () => true)
  expect(saved[0]?.title).toBe('updated after streaming')
  continuity.invalidate()
})

test('activity during hydration causes one later refresh and a deleted task cannot return', async () => {
  const privateTask = task('private')
  let resolve!: (value: unknown) => void
  let hydrations = 0
  const scheduled: Array<{ fire: () => void; canceled: boolean }> = []
  const continuity = createIncognitoContinuity({
    schedule(fire) {
      const item = { fire, canceled: false }
      scheduled.push(item)
      return () => {
        item.canceled = true
      }
    },
  })
  const client = {
    request(request: any) {
      if (request.type !== 'hydrateSession') throw new Error('unexpected save')
      hydrations++
      return new Promise((done) => {
        resolve = done
      })
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([privateTask]), false, () => true)
  noteIncognitoActivity(client, privateTask.id)
  scheduled[0]!.fire()
  expect(hydrations).toBe(1)
  resolve({ type: 'session', session: privateTask })
  await tick()
  expect(scheduled).toHaveLength(2)
  scheduled[1]!.fire()
  expect(hydrations).toBe(2)
  await continuity.reconcile(client, catalog([]), false, () => true)
  resolve({ type: 'session', session: privateTask })
  await tick()
  await continuity.reconcile(client, catalog([]), true, () => true)
  expect(hydrations).toBe(2)
  continuity.invalidate()
})

test('selected temporary runtime events request a fresh recovery snapshot', async () => {
  const { createLiveRuntimeStore } = await import('./live-runtime-store')
  const privateTask = task('private')
  let listener!: (event: any) => void
  let hydrations = 0
  const callbacks: Array<() => void> = []
  const continuity = createIncognitoContinuity({
    schedule(callback) {
      callbacks.push(callback)
      return () => {}
    },
  })
  const client = {
    connected: true,
    taskViewsAvailable: true,
    transcriptWindowsAvailable: true,
    runtimeEventsEnabled: true,
    subscribe(_id: string, _runtime: string, callback: (event: any) => void) {
      listener = callback
      return () => {}
    },
    async request(command: any) {
      if (command.type === 'hydrateSession') {
        hydrations++
        return { type: 'session', session: privateTask }
      }
      if (command.type === 'attachSession')
        return { type: 'sessionRuntime', runtimeId: 'runtime' }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([privateTask]), false, () => true)
  const live = createLiveRuntimeStore(() => {})
  await live.open(client, privateTask)
  listener({
    sessionId: privateTask.id,
    runtimeId: 'runtime',
    epoch: 'epoch',
    sequence: 1,
    event: { kind: 'textDelta', payload: 'more' },
  })
  expect(callbacks).toHaveLength(1)
  callbacks[0]!()
  await tick()
  expect(hydrations).toBe(2)
  live.clear()
  continuity.invalidate()
})

test('background temporary tasks refresh while busy and stop polling once settled', async () => {
  const running = { ...task('private'), status: 'working' as const }
  const completed = {
    ...running,
    status: 'idle' as const,
    title: 'finished in background',
  }
  const timers: Array<{ fire: () => void; delay: number; canceled: boolean }> =
    []
  const continuity = createIncognitoContinuity({
    schedule(fire, delay) {
      const timer = { fire, delay, canceled: false }
      timers.push(timer)
      return () => {
        timer.canceled = true
      }
    },
  })
  let source = running
  let saves: AgentSession[] = []
  let hydrations = 0
  const client = {
    async request(request: any) {
      if (request.type === 'hydrateSession') {
        hydrations++
        return { type: 'session', session: source }
      }
      if (request.type === 'saveTaskState') {
        saves = request.sessions
        return { type: 'taskStateSaved', sessions: saves }
      }
      if (request.type === 'loadTaskState') return catalog(saves)
      throw new Error(request.type)
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([running]), false, () => true)
  await tick()
  expect(timers.map((timer) => timer.delay)).toEqual([10_000])
  source = completed
  timers[0]!.fire()
  await tick()
  expect(hydrations).toBe(2)
  expect(timers).toHaveLength(1)
  await continuity.reconcile(client, catalog([]), true, () => true)
  expect(saves[0]?.title).toBe('finished in background')
  continuity.invalidate()
})

test('disconnect cancels background polling and failed captures retry while busy', async () => {
  const running = { ...task('private'), status: 'working' as const }
  const timers: Array<{ fire: () => void; canceled: boolean }> = []
  const continuity = createIncognitoContinuity({
    schedule(fire) {
      const timer = { fire, canceled: false }
      timers.push(timer)
      return () => {
        timer.canceled = true
      }
    },
  })
  let calls = 0
  const client = {
    async request() {
      if (++calls === 1) throw new Error('temporary failure')
      return { type: 'session', session: running }
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([running]), false, () => true)
  await tick()
  expect(timers).toHaveLength(1)
  timers[0]!.fire()
  await tick()
  expect(calls).toBe(2)
  expect(timers).toHaveLength(2)
  continuity.invalidate()
  expect(timers[1]!.canceled).toBe(true)
})

test('an idle temporary task retries a failed initial snapshot with bounded backoff', async () => {
  const privateTask = task('private')
  const timers: Array<{ fire: () => void; delay: number; canceled: boolean }> =
    []
  const continuity = createIncognitoContinuity({
    schedule(fire, delay) {
      const timer = { fire, delay, canceled: false }
      timers.push(timer)
      return () => {
        timer.canceled = true
      }
    },
  })
  let captures = 0
  let saved: AgentSession[] = []
  const client = {
    async request(request: any) {
      if (request.type === 'hydrateSession') {
        if (++captures < 3) throw new Error('temporary failure')
        return { type: 'session', session: privateTask }
      }
      if (request.type === 'saveTaskState') {
        saved = request.sessions
        return { type: 'taskStateSaved', sessions: saved }
      }
      if (request.type === 'loadTaskState') return catalog(saved)
      throw new Error(request.type)
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([privateTask]), false, () => true)
  await tick()
  expect(timers[0]?.delay).toBe(2000)
  timers[0]!.fire()
  await tick()
  expect(timers[1]?.delay).toBe(4000)
  timers[1]!.fire()
  await tick()
  expect(captures).toBe(3)
  expect(timers).toHaveLength(2)
  await continuity.reconcile(client, catalog([]), true, () => true)
  expect(saved[0]?.id).toBe(privateTask.id)
  continuity.invalidate()
})

test('a confirmed missing temporary session clears its old recovery snapshot', async () => {
  const privateTask = task('private')
  let found = true
  let saves = 0
  const client = {
    async request(request: any) {
      if (request.type === 'hydrateSession')
        return { type: 'session', session: found ? privateTask : null }
      if (request.type === 'saveTaskState') saves++
      throw new Error('unexpected save')
    },
  } as unknown as WakuClient
  const continuity = createIncognitoContinuity()
  await continuity.reconcile(client, catalog([privateTask]), false, () => true)
  await tick()
  found = false
  await continuity.reconcile(client, catalog([privateTask]), false, () => true)
  await tick()
  await continuity.reconcile(client, catalog([]), true, () => true)
  expect(saves).toBe(0)
  continuity.invalidate()
})

test('restored busy task settles its exact lost turn and fences an older hydration reply', async () => {
  const running = {
    ...task('private'),
    status: 'working' as const,
    history_generation: 2,
    metadata_revision: 3,
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as unknown as AgentSession
  const settled = {
    ...running,
    status: 'idle' as const,
    turns: [
      {
        ...running.turns[0]!,
        status: 'interrupted' as const,
        interruption: 'daemon' as const,
      },
    ],
  }
  const continuity = createIncognitoContinuity({ schedule: () => () => {} })
  let resident = running
  let holdHydration = false
  let finishHydration!: (response: unknown) => void
  let refreshes = 0
  const commands: any[] = []
  const client = {
    request(command: any, target?: string) {
      commands.push({ ...command, target })
      if (command.type === 'hydrateSession') {
        if (holdHydration)
          return new Promise((resolve) => {
            finishHydration = resolve
          })
        return Promise.resolve({ type: 'session', session: resident })
      }
      if (command.type === 'saveTaskState') {
        resident = command.sessions[0]
        return Promise.resolve({ type: 'taskStateSaved', sessions: [resident] })
      }
      if (command.type === 'loadTaskState')
        return Promise.resolve(catalog([resident]))
      if (command.type === 'settleLostTurn') {
        resident = settled
        return Promise.resolve({ type: 'session', session: settled })
      }
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([running]), false, () => true)
  await tick()
  holdHydration = true
  await continuity.reconcile(
    client,
    catalog([]),
    true,
    () => true,
    () => {
      refreshes++
    },
  )
  await tick()
  expect(commands.find((command) => command.type === 'settleLostTurn')).toEqual(
    {
      type: 'settleLostTurn',
      target: 'private',
      turnId: 'turn',
      historyGeneration: 2,
      metadataRevision: 3,
    },
  )
  expect(refreshes).toBe(1)
  finishHydration({ type: 'session', session: running })
  await tick()
  holdHydration = false
  await continuity.reconcile(client, catalog([]), true, () => true)
  const saves = commands.filter((command) => command.type === 'saveTaskState')
  expect(saves.at(-1).sessions[0].status).toBe('idle')
  expect(
    commands.filter((command) => command.type === 'settleLostTurn'),
  ).toHaveLength(1)
  continuity.invalidate()
})

test('an older daemon rejecting checked settlement leaves the restored task intact', async () => {
  const running = {
    ...task('private'),
    status: 'working' as const,
    turns: [{ id: 'turn', status: 'running' }],
  } as unknown as AgentSession
  const continuity = createIncognitoContinuity({ schedule: () => () => {} })
  const calls: string[] = []
  const client = {
    async request(command: any) {
      calls.push(command.type)
      if (command.type === 'hydrateSession')
        return { type: 'session', session: running }
      if (command.type === 'saveTaskState')
        return { type: 'taskStateSaved', sessions: [running] }
      if (command.type === 'loadTaskState') return catalog([running])
      if (command.type === 'settleLostTurn') throw new Error('unknown command')
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([running]), false, () => true)
  await tick()
  let refreshes = 0
  const result = await continuity.reconcile(
    client,
    catalog([]),
    true,
    () => true,
    () => {
      refreshes++
    },
  )
  await tick()
  expect(result.sessions[0]?.status).toBe('working')
  expect(calls.filter((command) => command === 'settleLostTurn')).toHaveLength(
    1,
  )
  expect(refreshes).toBe(0)
  expect(calls).not.toContain('start')
  continuity.invalidate()
})

test('a restored provider-confirmed temporary turn resumes once through the owning daemon', async () => {
  const running = {
    ...task('private'),
    status: 'working' as const,
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as unknown as AgentSession
  const settled = {
    ...running,
    status: 'idle' as const,
    turns: [
      {
        ...running.turns[0]!,
        status: 'interrupted' as const,
        interruption: 'daemon' as const,
      },
    ],
  }
  const continuity = createIncognitoContinuity({ schedule: () => () => {} })
  let resident = running
  const calls: string[] = []
  let refreshes = 0
  let planned = false
  const client = {
    async request(command: any) {
      calls.push(command.type)
      switch (command.type) {
        case 'checkLostTurnRecovery':
          return { type: 'ack' }
        case 'hydrateSession':
          return { type: 'session', session: resident }
        case 'saveTaskState':
          resident = command.sessions[0]
          return { type: 'taskStateSaved', sessions: [resident] }
        case 'loadTaskState':
          return catalog([resident])
        case 'settleLostTurn':
          planned = command.resumePlanned
          resident = settled
          return { type: 'session', session: settled }
        case 'getSettings':
          return {
            type: 'settings',
            settings: { provider_binary_overrides: {} },
          }
        case 'probeProvider':
          return {
            type: 'providerProbe',
            probe: { installed: true, path: '/provider' },
          }
        case 'startIfAbsent':
          return { type: 'started' }
        case 'resumeLostTurnPrompt':
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([running]), false, () => true)
  await tick()
  await continuity.reconcile(
    client,
    catalog([]),
    true,
    () => true,
    () => {
      refreshes++
    },
    () => true,
  )
  await tick()
  expect(planned).toBe(true)
  expect(calls.filter((call) => call === 'startIfAbsent')).toHaveLength(1)
  expect(calls.filter((call) => call === 'resumeLostTurnPrompt')).toHaveLength(
    1,
  )
  expect(refreshes).toBe(1)
  continuity.disconnect()
})

test('a turn the provider never started is interrupted without an automatic continuation', async () => {
  const running = {
    ...task('private'),
    status: 'connecting' as const,
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', status: 'running', provider_turn_started: false }],
  } as unknown as AgentSession
  const settled = { ...running, status: 'idle' as const }
  const calls: any[] = []
  const continuity = createIncognitoContinuity({ schedule: () => () => {} })
  const client = {
    async request(command: any) {
      calls.push(command)
      if (command.type === 'hydrateSession')
        return { type: 'session', session: running }
      if (command.type === 'saveTaskState')
        return { type: 'taskStateSaved', sessions: [running] }
      if (command.type === 'loadTaskState') return catalog([running])
      if (command.type === 'settleLostTurn')
        return { type: 'session', session: settled }
      throw new Error(command.type)
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([running]), false, () => true)
  await tick()
  await continuity.reconcile(client, catalog([]), true, () => true)
  await tick()
  expect(
    calls.find((call) => call.type === 'settleLostTurn').resumePlanned,
  ).toBeUndefined()
  expect(calls.some((call) => call.type === 'startIfAbsent')).toBe(false)
  continuity.disconnect()
})

test('repeated daemon losses stop automatic continuation after three attempts', async () => {
  const running = {
    ...task('private'),
    status: 'working' as const,
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as unknown as AgentSession
  const settled = {
    ...running,
    status: 'idle' as const,
    turns: [
      {
        ...running.turns[0]!,
        status: 'interrupted' as const,
        interruption: 'daemon' as const,
      },
    ],
  }
  let resident = running
  let starts = 0
  const planned: boolean[] = []
  const continuity = createIncognitoContinuity({ schedule: () => () => {} })
  const client = {
    async request(command: any) {
      switch (command.type) {
        case 'checkLostTurnRecovery':
          return { type: 'ack' }
        case 'hydrateSession':
          return { type: 'session', session: resident }
        case 'saveTaskState':
          resident = command.sessions[0]
          return { type: 'taskStateSaved', sessions: [resident] }
        case 'loadTaskState':
          return catalog([resident])
        case 'settleLostTurn':
          planned.push(Boolean(command.resumePlanned))
          resident = settled
          return { type: 'session', session: settled }
        case 'getSettings':
          return {
            type: 'settings',
            settings: { provider_binary_overrides: {} },
          }
        case 'probeProvider':
          return {
            type: 'providerProbe',
            probe: { installed: true, path: '/provider' },
          }
        case 'startIfAbsent':
          starts++
          return { type: 'started' }
        case 'resumeLostTurnPrompt':
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  for (let i = 0; i < 4; i++) {
    resident = running
    await continuity.reconcile(client, catalog([running]), false, () => true)
    await tick()
    continuity.disconnect()
    await continuity.reconcile(client, catalog([]), true, () => true)
    await tick()
  }
  expect(starts).toBe(3)
  expect(planned).toEqual([true, true, true, false])
  continuity.disconnect()
})

test('a daemon without continuation support settles without starting a provider', async () => {
  const running = {
    ...task('private'),
    status: 'working' as const,
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as unknown as AgentSession
  const commands: any[] = []
  const continuity = createIncognitoContinuity({ schedule: () => () => {} })
  const client = {
    async request(command: any) {
      commands.push(command)
      switch (command.type) {
        case 'hydrateSession':
          return { type: 'session', session: running }
        case 'saveTaskState':
          return { type: 'taskStateSaved', sessions: [running] }
        case 'loadTaskState':
          return catalog([running])
        case 'checkLostTurnRecovery':
          throw new Error('unknown command')
        case 'settleLostTurn':
          return { type: 'session', session: { ...running, status: 'idle' } }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([running]), false, () => true)
  await tick()
  await continuity.reconcile(client, catalog([]), true, () => true)
  await tick()
  expect(
    commands.find((command) => command.type === 'settleLostTurn').resumePlanned,
  ).toBeUndefined()
  expect(commands.some((command) => command.type === 'startIfAbsent')).toBe(
    false,
  )
  continuity.disconnect()
})

test('a late capability response cannot resume across a disconnected connection', async () => {
  const running = {
    ...task('private'),
    status: 'working' as const,
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as unknown as AgentSession
  let finish!: (value: unknown) => void
  const calls: string[] = []
  const continuity = createIncognitoContinuity({ schedule: () => () => {} })
  const client = {
    request(command: any) {
      calls.push(command.type)
      switch (command.type) {
        case 'hydrateSession':
          return Promise.resolve({ type: 'session', session: running })
        case 'saveTaskState':
          return Promise.resolve({
            type: 'taskStateSaved',
            sessions: [running],
          })
        case 'loadTaskState':
          return Promise.resolve(catalog([running]))
        case 'checkLostTurnRecovery':
          return new Promise((resolve) => {
            finish = resolve
          })
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([running]), false, () => true)
  await tick()
  await continuity.reconcile(client, catalog([]), true, () => true)
  continuity.disconnect()
  finish({ type: 'ack' })
  await tick()
  expect(calls).not.toContain('settleLostTurn')
  expect(calls).not.toContain('startIfAbsent')
})

test('Stop during capability negotiation suppresses automatic continuation', async () => {
  const running = {
    ...task('private'),
    status: 'working' as const,
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as unknown as AgentSession
  const calls: any[] = []
  let finish!: (value: unknown) => void
  const continuity = createIncognitoContinuity({ schedule: () => () => {} })
  const client = {
    request(command: any) {
      calls.push(command)
      switch (command.type) {
        case 'hydrateSession':
          return Promise.resolve({ type: 'session', session: running })
        case 'saveTaskState':
          return Promise.resolve({
            type: 'taskStateSaved',
            sessions: [running],
          })
        case 'loadTaskState':
          return Promise.resolve(catalog([running]))
        case 'checkLostTurnRecovery':
          return new Promise((resolve) => {
            finish = resolve
          })
        case 'settleLostTurn':
          return Promise.resolve({
            type: 'session',
            session: { ...running, status: 'idle' },
          })
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([running]), false, () => true)
  await tick()
  await continuity.reconcile(client, catalog([]), true, () => true)
  expect(stopTaskRecovery(client, 'private')).toBe(true)
  finish({ type: 'ack' })
  await tick()
  expect(
    calls.find((call) => call.type === 'settleLostTurn').resumePlanned,
  ).toBeUndefined()
  expect(calls.some((call) => call.type === 'startIfAbsent')).toBe(false)
  continuity.disconnect()
})

test('Stop while provider startup is pending prevents the continuation prompt', async () => {
  const running = {
    ...task('private'),
    status: 'working' as const,
    provider_cursor: { provider: 'codex', threadId: 'thread' },
    turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
  } as unknown as AgentSession
  const settled = {
    ...running,
    status: 'idle' as const,
    turns: [
      {
        ...running.turns[0]!,
        status: 'interrupted' as const,
        interruption: 'daemon' as const,
      },
    ],
  }
  let resident = running
  let finishStart!: (value: unknown) => void
  const calls: string[] = []
  const continuity = createIncognitoContinuity({ schedule: () => () => {} })
  const client = {
    request(command: any) {
      calls.push(command.type)
      switch (command.type) {
        case 'hydrateSession':
          return Promise.resolve({ type: 'session', session: resident })
        case 'saveTaskState':
          resident = command.sessions[0]
          return Promise.resolve({
            type: 'taskStateSaved',
            sessions: [resident],
          })
        case 'loadTaskState':
          return Promise.resolve(catalog([resident]))
        case 'checkLostTurnRecovery':
          return Promise.resolve({ type: 'ack' })
        case 'settleLostTurn':
          resident = settled
          return Promise.resolve({ type: 'session', session: settled })
        case 'getSettings':
          return Promise.resolve({
            type: 'settings',
            settings: { provider_binary_overrides: {} },
          })
        case 'probeProvider':
          return Promise.resolve({
            type: 'providerProbe',
            probe: { installed: true, path: '/provider' },
          })
        case 'startIfAbsent':
          return new Promise((resolve) => {
            finishStart = resolve
          })
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  await continuity.reconcile(client, catalog([running]), false, () => true)
  await tick()
  await continuity.reconcile(client, catalog([]), true, () => true)
  await tick()
  expect(calls).toContain('startIfAbsent')
  expect(stopTaskRecovery(client, 'private')).toBe(true)
  finishStart({ type: 'started' })
  await tick()
  expect(calls).not.toContain('resumeLostTurnPrompt')
  continuity.disconnect()
})

test.each([false, true])(
  'an unconfirmed temporary continuation reports without replay (disconnected: %s)',
  async (disconnected) => {
    const running = {
      ...task('private'),
      status: 'working' as const,
      provider_cursor: { provider: 'codex', threadId: 'thread' },
      turns: [{ id: 'turn', status: 'running', provider_turn_started: true }],
    } as unknown as AgentSession
    const settled = {
      ...running,
      status: 'idle' as const,
      turns: [
        {
          ...running.turns[0]!,
          status: 'interrupted' as const,
          interruption: 'daemon' as const,
        },
      ],
    }
    const continuity = createIncognitoContinuity({ schedule: () => () => {} })
    let resident = running
    let prompts = 0
    let attachments = 0
    let rejectPrompt!: (error: Error) => void
    const warnings: string[] = []
    const client = {
      async request(command: any) {
        switch (command.type) {
          case 'attachSession':
            attachments++
            return { type: 'sessionRuntime', runtimeId: null }
          case 'checkLostTurnRecovery':
            return { type: 'ack' }
          case 'hydrateSession':
            return { type: 'session', session: resident }
          case 'saveTaskState':
            resident = command.sessions[0]
            return { type: 'taskStateSaved', sessions: [resident] }
          case 'loadTaskState':
            return catalog([resident])
          case 'settleLostTurn':
            resident = settled
            return { type: 'session', session: settled }
          case 'getSettings':
            return {
              type: 'settings',
              settings: { provider_binary_overrides: {} },
            }
          case 'probeProvider':
            return {
              type: 'providerProbe',
              probe: { installed: true, path: '/provider' },
            }
          case 'startIfAbsent':
            return { type: 'started' }
          case 'resumeLostTurnPrompt':
            prompts++
            return await new Promise((_, reject) => {
              rejectPrompt = reject
            })
          default:
            throw new Error(command.type)
        }
      },
    } as unknown as WakuClient
    await continuity.reconcile(client, catalog([running]), false, () => true)
    await tick()
    await continuity.reconcile(
      client,
      catalog([]),
      true,
      () => true,
      () => {},
      () => true,
      (session) => warnings.push(session.id),
    )
    await tick()
    expect(prompts).toBe(1)
    if (disconnected) continuity.disconnect()
    rejectPrompt(new Error('acknowledgement lost'))
    await tick()
    expect(warnings).toEqual(['private'])
    expect(prompts).toBe(1)
    if (!disconnected) {
      resident = running
      await continuity.reconcile(client, catalog([running]), false, () => true)
      await tick()
      reportMissingRuntime(client, 'private')
      await tick()
      expect(attachments).toBe(0)
      expect(prompts).toBe(1)
    }
    continuity.disconnect()
  },
)
