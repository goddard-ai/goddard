import { expect, test } from 'bun:test'
import type { AgentSession, ResponsePayload, WakuClient } from '@waku/client'
import { createLostRuntimeRecovery } from './lost-runtime-recovery'
import { createRecoveryDispatchJournal, type RecoveryDispatchJournal } from './recovery-dispatch-journal'
import { stopTaskRecovery } from './recovery-stop'
import { newTask } from './new-task'
import { createLiveRuntimeStore } from './live-runtime-store'
import { reportMissingRuntime } from './missing-runtime'

type Catalog = Extract<ResponsePayload, { type: 'taskState' }>
const tick = () => new Promise((resolve) => setTimeout(resolve, 0))
function setup(watchIntervalMs = 15_000) {
  const running = {
    ...newTask('project'),
    id: 'task',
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
  const catalog = (session = running) =>
    ({
      type: 'taskState',
      projects: [{ id: 'project', path: '/repo' }],
      sessions: [session],
      defaultCwd: '',
      projectlessRoot: null,
    }) as unknown as Catalog
  const state = {
    session: running,
    current: true,
    runtimeAt: 0,
    attachCount: 0,
    failSettle: false,
    losePrompt: false,
    deferredAttach: false,
    deferredPrompt: false,
    supportsRecovery: true,
  }
  const calls: any[] = []
  let finishAttach!: (response: unknown) => void
  let rejectPrompt!: (error: Error) => void
  const client = {
    connected: true,
    subscribeConnectionState: () => () => {},
    async request(command: any, sessionId?: string, runtimeId?: string) {
      calls.push({ command, sessionId, runtimeId })
      switch (command.type) {
        case 'attachSession':
          state.attachCount++
          if (state.deferredAttach)
            return await new Promise((resolve) => {
              finishAttach = resolve
            })
          return {
            type: 'sessionRuntime',
            runtimeId:
              state.runtimeAt && state.attachCount >= state.runtimeAt
                ? 'existing'
                : null,
          }
        case 'hydrateSession':
          return { type: 'session', session: state.session }
        case 'checkLostTurnRecovery':
          if (!state.supportsRecovery) throw new Error('unsupported')
          return { type: 'ack' }
        case 'settleLostTurn':
          if (state.failSettle) throw new Error('changed')
          state.session = settled
          return { type: 'session', session: settled }
        case 'stopLostTurn':
          state.session = {
            ...settled,
            turns: [{ ...settled.turns[0]!, interruption: 'you' }],
          }
          return { type: 'session', session: state.session }
        case 'loadTaskState':
          return catalog(state.session)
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
          if (state.deferredPrompt)
            return await new Promise((_, reject) => { rejectPrompt = reject })
          if (state.losePrompt) throw new Error('lost acknowledgement')
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const recovery = createLostRuntimeRecovery(async () => {}, watchIntervalMs)
  let changes = 0
  let journal: RecoveryDispatchJournal | null | undefined
  const warnings: string[] = []
  const observe = (fresh = true) =>
    recovery.observe(
      client,
      catalog(),
      fresh,
      () => state.current,
      () => {
        changes++
      },
      (task) => warnings.push(task.id),
      journal,
    )
  return {
    running,
    settled,
    catalog,
    state,
    calls,
    client,
    recovery,
    observe,
    changes: () => changes,
    warnings,
    setJournal: (value: RecoveryDispatchJournal | null) => { journal = value },
    finish: (response: unknown) => finishAttach(response),
    rejectPrompt: () => rejectPrompt(new Error('disconnected')),
  }
}

test('a busy background task losing its runtime enters guarded recovery without reconnect', async () => {
  const f = setup(5)
  f.state.runtimeAt = 1
  f.observe(true)
  try {
    await tick()
    expect(f.calls.some((call) => call.command.type === 'settleLostTurn')).toBe(false)
    f.state.runtimeAt = 0
    const deadline = Date.now() + 500
    while (!f.calls.some((call) => call.command.type === 'resumeLostTurnPrompt') && Date.now() < deadline)
      await new Promise((resolve) => setTimeout(resolve, 5))
    expect(f.calls.filter((call) => call.command.type === 'settleLostTurn')).toHaveLength(1)
    expect(f.calls.filter((call) => call.command.type === 'resumeLostTurnPrompt')).toHaveLength(1)
  } finally {
    f.recovery.disconnect()
  }
})

test('background checks never resume a task whose provider exit already failed the turn', async () => {
  const f = setup(5)
  f.state.runtimeAt = 1
  f.observe(true)
  try {
    await tick()
    f.state.runtimeAt = 0
    f.state.session = {
      ...f.running,
      status: 'failed',
      turns: [{ ...f.running.turns[0]!, status: 'interrupted', interruption: 'provider' }],
    }
    const deadline = Date.now() + 500
    while (!f.calls.some((call) => call.command.type === 'hydrateSession') && Date.now() < deadline)
      await new Promise((resolve) => setTimeout(resolve, 5))
    expect(f.calls.some((call) => call.command.type === 'hydrateSession')).toBe(true)
    expect(f.calls.some((call) => call.command.type === 'settleLostTurn')).toBe(false)
    expect(f.calls.some((call) => call.command.type === 'resumeLostTurnPrompt')).toBe(false)
  } finally {
    f.recovery.disconnect()
  }
})

test('a confirmed ordinary task resumes only after four missing runtime observations', async () => {
  const f = setup()
  f.observe()
  await tick()
  expect(f.state.attachCount).toBe(4)
  const settle = f.calls.find((call) => call.command.type === 'settleLostTurn')!
  expect(settle.command).toMatchObject({ turnId: 'turn', resumePlanned: true })
  expect(
    f.calls.filter((call) => call.command.type === 'startIfAbsent'),
  ).toHaveLength(1)
  expect(
    f.calls.filter((call) => call.command.type === 'resumeLostTurnPrompt'),
  ).toHaveLength(1)
  expect(f.changes()).toBe(1)
  f.recovery.disconnect()
})

test('an existing or newly appearing runtime is never settled', async () => {
  for (const runtimeAt of [1, 2, 4]) {
    const f = setup()
    f.state.runtimeAt = runtimeAt
    f.observe()
    await tick()
    expect(f.state.attachCount).toBe(runtimeAt)
    expect(f.calls.some((call) => call.command.type === 'settleLostTurn')).toBe(
      false,
    )
    f.recovery.disconnect()
  }
})

test('opening a busy task whose runtime vanished triggers scoped recovery on the same connection', async () => {
  const f = setup()
  f.state.runtimeAt = 1
  f.observe()
  await tick()
  f.state.runtimeAt = 0
  Object.assign(f.client, {
    runtimeEventsEnabled: true,
    taskViewsAvailable: true,
    transcriptWindowsAvailable: true,
  })
  const live = createLiveRuntimeStore(() => {})
  await live.open(f.client, f.running)
  await tick()
  expect(f.calls.filter((call) => call.command.type === 'settleLostTurn')).toHaveLength(1)
  expect(f.calls.filter((call) => call.command.type === 'resumeLostTurnPrompt')).toHaveLength(1)
  live.clear()
  f.recovery.disconnect()
})

test('a missing-runtime report cannot recover another task or a retired connection', async () => {
  const f = setup()
  f.state.runtimeAt = 1
  f.observe()
  await tick()
  f.state.runtimeAt = 0
  reportMissingRuntime(f.client, 'other')
  await tick()
  f.recovery.disconnect()
  reportMissingRuntime(f.client, 'task')
  await tick()
  expect(f.calls.some((call) => call.command.type === 'settleLostTurn')).toBe(false)
})

test('a later missing-runtime report retains the unavailable journal guard', async () => {
  const f = setup()
  f.setJournal(null)
  f.state.runtimeAt = 1
  f.observe()
  await tick()
  f.observe(false)
  f.state.runtimeAt = 0
  reportMissingRuntime(f.client, 'task')
  await tick()
  expect(f.warnings).toEqual(['task'])
  expect(f.calls.some((call) => call.command.type === 'settleLostTurn')).toBe(false)
  f.recovery.disconnect()
})

test('nonfresh updates and stale or unconfirmed tasks do not trigger continuation', async () => {
  const ordinary = setup()
  ordinary.observe(false)
  await tick()
  expect(ordinary.calls).toHaveLength(0)
  ordinary.recovery.disconnect()
  const changed = setup()
  changed.state.failSettle = true
  changed.observe()
  await tick()
  expect(
    changed.calls.some((call) => call.command.type === 'startIfAbsent'),
  ).toBe(false)
  changed.recovery.disconnect()
  const unconfirmed = setup()
  unconfirmed.state.session = {
    ...unconfirmed.running,
    turns: [{ ...unconfirmed.running.turns[0]!, provider_turn_started: false }],
  }
  unconfirmed.observe()
  await tick()
  expect(
    unconfirmed.calls.find((call) => call.command.type === 'settleLostTurn')
      .command.resumePlanned,
  ).toBeUndefined()
  expect(
    unconfirmed.calls.some((call) => call.command.type === 'startIfAbsent'),
  ).toBe(false)
  unconfirmed.recovery.disconnect()
})

test('Stop before attachment settles the turn without automatically continuing it', async () => {
  const f = setup()
  f.state.deferredAttach = true
  f.observe()
  expect(stopTaskRecovery(f.client, 'task')).toBe(true)
  f.state.deferredAttach = false
  f.finish({ type: 'sessionRuntime', runtimeId: null })
  await tick()
  expect(
    f.calls.find((call) => call.command.type === 'settleLostTurn').command
      .resumePlanned,
  ).toBeUndefined()
  expect(f.calls.some((call) => call.command.type === 'startIfAbsent')).toBe(
    false,
  )
  expect(f.warnings).toEqual([])
  f.recovery.disconnect()
})

test('a retired connection cannot settle a late attachment or replay an uncertain prompt', async () => {
  const stale = setup()
  stale.state.deferredAttach = true
  stale.observe()
  stale.recovery.disconnect()
  stale.finish({ type: 'sessionRuntime', runtimeId: null })
  await tick()
  expect(
    stale.calls.some((call) => call.command.type === 'settleLostTurn'),
  ).toBe(false)
  expect(stale.warnings).toEqual([])
  const uncertain = setup()
  uncertain.state.losePrompt = true
  uncertain.observe()
  await tick()
  expect(
    uncertain.calls.filter(
      (call) => call.command.type === 'resumeLostTurnPrompt',
    ),
  ).toHaveLength(1)
  expect(uncertain.changes()).toBe(1)
  expect(uncertain.warnings).toEqual(['task'])
  uncertain.recovery.disconnect()
})

test('remote composer Stop fences ordinary recovery before a runtime attaches', async () => {
  const { remoteComposerActions } = await import('./remote-composer')
  const f = setup()
  f.state.deferredAttach = true
  f.observe()
  f.state.deferredAttach = false
  let refreshes = 0
  const actions = remoteComposerActions(
    f.client,
    () => true,
    async () => {},
    () => {
      refreshes++
    },
    async () => [],
  )
  await actions.stop(f.running)
  f.finish({ type: 'sessionRuntime', runtimeId: null })
  await tick()
  expect(refreshes).toBe(1)
  expect(f.calls.some((call) => call.command.type === 'stopLostTurn')).toBe(true)
  expect(
    f.calls.some((call) => call.command.type === 'resumeLostTurnPrompt'),
  ).toBe(false)
  f.recovery.disconnect()
})

test('older daemons settle without attempting an unsupported continuation', async () => {
  const f = setup()
  f.state.supportsRecovery = false
  f.observe()
  await tick()
  expect(
    f.calls.find((call) => call.command.type === 'settleLostTurn').command
      .resumePlanned,
  ).toBeUndefined()
  expect(f.calls.some((call) => call.command.type === 'startIfAbsent')).toBe(
    false,
  )
  f.recovery.disconnect()
})

test('repeated daemon loss stops automatic continuation after three attempts', async () => {
  const f = setup()
  for (let attempt = 0; attempt < 4; attempt++) {
    f.state.session = f.running
    f.state.attachCount = 0
    f.observe()
    await tick()
    f.recovery.disconnect()
  }
  expect(
    f.calls.filter((call) => call.command.type === 'startIfAbsent'),
  ).toHaveLength(3)
  expect(
    f.calls
      .filter((call) => call.command.type === 'settleLostTurn')
      .map((call) => Boolean(call.command.resumePlanned)),
  ).toEqual([true, true, true, false])
})

test('a completed turn resets the consecutive recovery budget', async () => {
  const f = setup()
  for (let attempt = 0; attempt < 3; attempt++) {
    f.state.session = f.running
    f.state.attachCount = 0
    f.observe()
    await tick()
    f.recovery.disconnect()
  }
  const completed = {
    ...f.settled,
    turns: [{ ...f.settled.turns[0]!, status: 'completed' as const }],
  }
  f.state.session = completed
  f.recovery.observe(
    f.client,
    f.catalog(completed),
    false,
    () => true,
    () => {},
  )
  await tick()
  f.state.session = f.running
  f.state.attachCount = 0
  f.observe()
  await tick()
  expect(
    f.calls.filter((call) => call.command.type === 'startIfAbsent'),
  ).toHaveLength(4)
  f.recovery.disconnect()
})

test('a lost acknowledgement after dispatch warns across disconnect without replay', async () => {
  const f = setup()
  f.state.deferredPrompt = true
  f.observe()
  await tick()
  expect(
    f.calls.filter((call) => call.command.type === 'resumeLostTurnPrompt'),
  ).toHaveLength(1)
  f.recovery.disconnect()
  f.state.current = false
  f.rejectPrompt()
  await tick()
  expect(f.warnings).toEqual(['task'])
  expect(
    f.calls.filter((call) => call.command.type === 'resumeLostTurnPrompt'),
  ).toHaveLength(1)
})

test('a user Stop suppresses the warning for an in-flight continuation', async () => {
  const f = setup()
  f.state.deferredPrompt = true
  f.observe()
  await tick()
  expect(stopTaskRecovery(f.client, 'task')).toBe(true)
  f.rejectPrompt()
  await tick()
  expect(f.warnings).toEqual([])
  f.recovery.disconnect()
})

test('a pending dispatch survives restart and is shown before any automatic retry', async () => {
  const entries = new Map<string, string>()
  const storage = {
    getItem: (key: string) => entries.get(key) ?? null,
    setItem: (key: string, value: string) => {
      entries.set(key, value)
    },
    removeItem: (key: string) => {
      entries.delete(key)
    },
  } as Storage
  const journal = createRecoveryDispatchJournal('daemon', storage)
  const f = setup()
  f.setJournal(journal)
  f.state.deferredPrompt = true
  f.observe()
  await tick()
  expect(journal.read('task')).not.toBeNull()
  f.recovery.disconnect()
  const next = createLostRuntimeRecovery(async () => {})
  const warnings: Array<() => void> = []
  next.observe(
    f.client,
    f.catalog(f.settled),
    true,
    () => true,
    () => {},
    (_task, dismiss) => {
      if (dismiss) warnings.push(dismiss)
    },
    journal,
  )
  await tick()
  expect(warnings).toHaveLength(1)
  expect(
    f.calls.filter((call) => call.command.type === 'resumeLostTurnPrompt'),
  ).toHaveLength(1)
  warnings[0]!()
  expect(journal.read('task')).toBeNull()
  f.rejectPrompt()
  await tick()
  next.disconnect()
})

test('a successful continuation clears its dispatch record', async () => {
  const entries = new Map<string, string>()
  const storage = {
    getItem: (key: string) => entries.get(key) ?? null,
    setItem: (key: string, value: string) => {
      entries.set(key, value)
    },
    removeItem: (key: string) => {
      entries.delete(key)
    },
  } as Storage
  const journal = createRecoveryDispatchJournal('daemon', storage)
  const f = setup()
  f.setJournal(journal)
  f.observe()
  await tick()
  expect(journal.read('task')).toBeNull()
  expect(f.warnings).toEqual([])
  f.recovery.disconnect()
})

test('unavailable recovery storage prevents sending a continuation', async () => {
  const storage = {
    getItem: () => null,
    setItem: () => {
      throw new Error('storage unavailable')
    },
    removeItem: () => {},
  } as unknown as Storage
  const f = setup()
  f.setJournal(createRecoveryDispatchJournal('daemon', storage))
  f.observe()
  await tick()
  expect(
    f.calls.some((call) => call.command.type === 'resumeLostTurnPrompt'),
  ).toBe(false)
  expect(f.warnings).toEqual(['task'])
  f.recovery.disconnect()
})

test('private tasks do not read or write ordinary recovery records', async () => {
  const f = setup()
  const journal = {
    read: () => {
      throw new Error('private task touched disk')
    },
    begin: () => {
      throw new Error('private task touched disk')
    },
    clear: () => {
      throw new Error('private task touched disk')
    },
  }
  f.recovery.observe(
    f.client,
    f.catalog({ ...f.running, incognito: true }),
    true,
    () => true,
    () => {},
    () => {
      throw new Error('unexpected warning')
    },
    journal,
  )
  await tick()
  expect(f.calls).toEqual([])
  f.recovery.disconnect()
})

test('an unavailable recovery scope leaves the lost turn untouched', async () => {
  const f = setup()
  f.setJournal(null)
  f.observe()
  await tick()
  expect(f.calls.some((call) => call.command.type === 'settleLostTurn')).toBe(
    false,
  )
  expect(f.warnings).toEqual(['task'])
  f.recovery.disconnect()
})
