import { expect, test } from 'bun:test'
import { watchPromptWarnings } from './prompt-warning'
import { WakuRpcError, type AgentSession, type WakuClient } from '@waku/client'
import { createCheckpointCoordinator } from './checkpoint-coordinator'

const linked = { kind: 'worktree', path: '/linked' }
const task = {
  id: 'task',
  project_id: 'project',
  status: 'idle',
  history_generation: 3,
  turns: [{ id: 'turn', turn_count: 2, status: 'completed' }],
  workspace: linked,
}

function setup(
  hydrated: object,
  listed: object,
  completion: object = { ...task, detail_loaded: false, turns: [] },
) {
  const captures: unknown[] = []
  const coordinator = createCheckpointCoordinator(() => {})
  coordinator.setClient({
    async request(command: { type: string; operation?: unknown }) {
      if (command.type === 'hydrateSession') return { type: 'session', session: hydrated }
      if (command.type === 'loadTaskState')
        return {
          type: 'taskState',
          projects: [{ id: 'project', path: '/primary' }],
          sessions: [listed],
        }
      captures.push(command.operation)
      return { type: 'workspace', result: { type: 'checkpoint' } }
    },
  } as unknown as WakuClient)
  coordinator.observe([{ ...task, status: 'working' } as unknown as AgentSession])
  coordinator.observe([completion as AgentSession])
  return { captures, settled: coordinator.ensure(task.id) }
}

test('turn completion and queued dispatch share a single checkpoint in the owned checkout', async () => {
  for (const [workspace, cwd] of [
    [linked, '/linked'],
    [undefined, '/primary'],
  ] as const) {
    const session = { ...task, workspace }
    const { captures, settled } = setup(session, session)
    await settled
    expect(captures).toEqual([
      {
        type: 'captureTurn',
        cwd,
        session_id: 'task',
        turn_count: 2,
        untouched: false,
        identity: { turn_id: 'turn', history_generation: 3 },
      },
    ])
  }
})

test('the pending capture identifies the settled turn only while its checkpoint is in flight', async () => {
  const started = Promise.withResolvers<void>()
  const checkpoint = {
    turn_count: 2,
    git_ref: 'refs/fixture',
    status: 'ready',
    files: [{ path: 'file', additions: 1, deletions: 0 }],
    additions: 1,
    deletions: 0,
    created_at: 0,
  }
  const captured = Promise.withResolvers<{
    type: string
    result: { type: string; checkpoint: typeof checkpoint }
  }>()
  const coordinator = createCheckpointCoordinator()
  coordinator.setClient({
    async request(command: { type: string }) {
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return {
          type: 'taskState',
          projects: [{ id: 'project', path: '/primary' }],
          sessions: [task],
        }
      started.resolve()
      return captured.promise
    },
  } as unknown as WakuClient)
  coordinator.observe([{ ...task, status: 'working' } as unknown as AgentSession])
  expect(coordinator.state.capturing.task).toBeUndefined()
  coordinator.observe([task as unknown as AgentSession])
  const pending = coordinator.ensure(task.id)
  await started.promise
  expect(coordinator.state.capturing.task).toBe('turn')
  captured.resolve({ type: 'workspace', result: { type: 'checkpoint', checkpoint } })
  await pending
  expect(coordinator.state.capturing.task).toBeUndefined()
  expect(coordinator.state.captured.task).toEqual({
    turnId: 'turn',
    historyGeneration: 3,
    cwd: '/linked',
    checkpoint,
  })
  coordinator.setClient(null)
  expect(coordinator.state.captured.task).toBeUndefined()
})

test('checkpoint capture rejects pending, transferred or stale task state before any workspace operation', async () => {
  for (const change of [
    { workspace: { kind: 'newWorktree' } },
    { workspace: { ...linked, adoptedBy: 'next' } },
    { workspace: { ...linked, path: '/other' } },
    { workspace: undefined },
    { archived_at: 12 },
    { history_generation: 4 },
    { status: 'working' },
    { id: 'another' },
  ]) {
    for (const [loaded, listed] of [
      [task, { ...task, ...change }],
      [{ ...task, ...change }, task],
    ] as const) {
      const { captures, settled } = setup(loaded, listed)
      await expect(settled).rejects.toThrow()
      expect(captures).toEqual([])
    }
  }
})

test('a second completed turn does not inherit an older pending checkpoint', async () => {
  const errors: string[] = []
  const coordinator = createCheckpointCoordinator((message) => errors.push(message))
  const pending: Array<(response: unknown) => void> = []
  const captured: string[] = []
  coordinator.setClient({
    async request(command: { type: string; operation: { identity: { turn_id: string } } }) {
      if (command.type === 'hydrateSession') return new Promise((resolve) => pending.push(resolve))
      if (command.type === 'loadTaskState')
        return {
          type: 'taskState',
          projects: [{ id: 'project', path: '/primary' }],
          sessions: [{ ...task, detail_loaded: false, turns: [] }],
        }
      captured.push(command.operation.identity.turn_id)
      return { type: 'workspace', result: { type: 'checkpoint' } }
    },
  } as unknown as WakuClient)
  function finish(completion = task) {
    coordinator.observe([{ ...task, status: 'working' } as unknown as AgentSession])
    coordinator.observe([completion as unknown as AgentSession])
    return coordinator.ensure(task.id)
  }
  const first = finish()
  const next = { ...task, turns: [{ id: 'next', turn_count: 3, status: 'completed' }] }
  const second = finish(next)
  pending[0]!({ type: 'session', session: task })
  await expect(first).rejects.toThrow()
  pending[1]!({
    type: 'session',
    session: next,
  })
  await second
  expect(captured).toEqual(['next'])
  expect(errors).toEqual([])
})

test('a failed automatic checkpoint can retry without a queued prompt and stays scoped to the original task and connection', async () => {
  const coordinator = createCheckpointCoordinator()
  const calls: string[] = []
  let fail = true
  const client = {
    async request(command: { type: string }) {
      calls.push(command.type)
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState')
        return {
          type: 'taskState',
          projects: [{ id: 'project', path: '/primary' }],
          sessions: [task],
        }
      if (fail) throw new Error('Checkpoint unavailable')
      return { type: 'workspace', result: { type: 'checkpoint' } }
    },
  } as unknown as WakuClient
  coordinator.setClient(client)
  function finish() {
    coordinator.observe([{ ...task, status: 'working' } as unknown as AgentSession])
    coordinator.observe([task as unknown as AgentSession])
    return coordinator.ensure(task.id)
  }
  await expect(finish()).rejects.toThrow('Checkpoint unavailable')
  expect(coordinator.state.errors.task).toBe('Checkpoint unavailable')
  calls.length = 0
  coordinator.retry('other')
  expect(calls).toEqual([])
  fail = false
  coordinator.retry(task.id)
  coordinator.retry(task.id)
  await coordinator.ensure(task.id)
  expect(calls).toEqual(['hydrateSession', 'loadTaskState', 'workspace'])
  expect(coordinator.state.errors.task).toBeUndefined()
  fail = true
  await expect(finish()).rejects.toThrow()
  coordinator.setClient(null)
  expect(coordinator.state.errors.task).toBeUndefined()
  calls.length = 0
  coordinator.retry(task.id)
  expect(calls).toEqual([])
})

test('retry never captures a different turn, history generation or checkout after an unseen change', async () => {
  for (const change of [
    { turns: [{ ...task.turns[0], id: 'replacement' }] },
    { history_generation: 4 },
    { workspace: { ...linked, path: '/other' } },
  ]) {
    let session = { ...task }
    let writes = 0
    const coordinator = createCheckpointCoordinator()
    coordinator.setClient({
      async request(command: { type: string }) {
        if (command.type === 'hydrateSession') return { type: 'session', session }
        if (command.type === 'loadTaskState')
          return {
            type: 'taskState',
            projects: [{ id: 'project', path: '/primary' }],
            sessions: [session],
          }
        writes++
        throw new Error('Lost acknowledgement')
      },
    } as unknown as WakuClient)
    coordinator.observe([{ ...task, status: 'working' } as unknown as AgentSession])
    coordinator.observe([task as unknown as AgentSession])
    await expect(coordinator.ensure(task.id)).rejects.toThrow('Lost acknowledgement')
    session = { ...task, ...change }
    coordinator.retry(task.id)
    await expect(coordinator.ensure(task.id)).rejects.toThrow('original turn or checkout changed')
    expect(writes).toBe(1)
    expect(coordinator.state.errors.task).toBeUndefined()
  }
})

test('a temporary session never creates an end snapshot, even after a stale list update', async () => {
  const temporary = { ...task, incognito: true }
  for (const [loaded, listed] of [
    [temporary, task],
    [task, temporary],
  ] as const) {
    const { captures, settled } = setup(loaded, listed)
    await settled
    expect(captures).toEqual([])
  }
  const coordinator = createCheckpointCoordinator()
  const calls: unknown[] = []
  coordinator.setClient({
    request: async (command: unknown) => calls.push(command),
  } as unknown as WakuClient)
  coordinator.observe([{ ...temporary, status: 'working' } as unknown as AgentSession])
  coordinator.observe([temporary as unknown as AgentSession])
  await coordinator.ensure(task.id)
  expect(calls).toEqual([])
})

test('interrupted planning skips only known read-only turns; tool use is conservative in execution', async () => {
  for (const [phase, detail, activity, expected] of [
    ['planning', true, {}, 'skip'],
    ['planning', true, { kind: 'command' }, 'skip'],
    ['planning', true, { kind: 'tool', file_changes: [{ path: 'edited' }] }, 'full'],
    ['planning', false, {}, 'full'],
    ['executing', true, {}, 'untouched'],
    ['executing', true, { kind: 'tool' }, 'full'],
    ['executing', false, {}, 'full'],
  ] as const) {
    const session = {
      ...task,
      phase,
      detail_loaded: detail,
      turns: [{ ...task.turns[0], status: 'interrupted' }],
      transcript_blocks: [
        {
          turn_id: 'prior',
          content: { kind: 'activities', data: [{ kind: 'tool', file_changes: [{}] }] },
        },
        { turn_id: 'turn', content: { kind: 'activities', data: [activity] } },
      ],
    }
    const { captures, settled } = setup(session, session)
    await settled
    expect(captures).toEqual(
      expected === 'skip' ? [] : [expect.objectContaining({ untouched: expected === 'untouched' })],
    )
  }
})

test('retry saved errors but reuse ready and unavailable checkpoint outcomes', async () => {
  for (const status of ['error', 'ready', 'unavailable']) {
    const session = { ...task, turns: [{ ...task.turns[0], checkpoint: { status } }] }
    const { captures, settled } = setup(session, session)
    await settled
    expect(captures).toHaveLength(status === 'error' ? 1 : 0)
  }
})

test('a new turn in the catalog blocks capture even if history generation is unchanged', async () => {
  const { captures, settled } = setup(task, {
    ...task,
    turns: [{ ...task.turns[0], id: 'replacement' }],
  })
  await expect(settled).rejects.toThrow('workspace changed')
  expect(captures).toEqual([])
})

function failedCapture() {
  const coordinator = createCheckpointCoordinator()
  const state = { session: task, attempts: 0, transport: false, failCatalog: false }
  const warnings: unknown[] = []
  const started = Promise.withResolvers<void>()
  const release = Promise.withResolvers<void>()
  const client = {
    connected: true,
    async request(command: { type: string }) {
      if (command.type === 'hydrateSession') return { type: 'session', session: state.session }
      if (command.type === 'loadTaskState') {
        if (state.failCatalog) throw new WakuRpcError('catalog error')
        return {
          type: 'taskState',
          projects: [{ id: 'project', path: '/repo' }],
          sessions: [state.session],
        }
      }
      state.attempts++
      started.resolve()
      await release.promise
      if (state.transport) throw new Error('lost acknowledgement')
      throw new WakuRpcError('Git snapshot failed')
    },
  } as unknown as WakuClient
  watchPromptWarnings(client, (id, warning) => warnings.push({ id, warning }))
  coordinator.setClient(client)
  function finish() {
    coordinator.observe([{ ...task, status: 'working' } as unknown as AgentSession])
    coordinator.observe([task as unknown as AgentSession])
    return coordinator.waitForQueue(task.id)
  }
  return {
    coordinator,
    finish,
    state,
    warnings,
    started: started.promise,
    release: release.resolve,
  }
}

test('a queued send waits for the ending snapshot, warns on a confirmed failure and leaves archive cleanup strict', async () => {
  const f = failedCapture()
  let sent = false
  const queue = f.finish().then(() => {
    sent = true
  })
  const cleanup = f.coordinator.ensure(task.id)
  await f.started
  expect(sent).toBe(false)
  f.release()
  await expect(cleanup).rejects.toThrow('Git snapshot failed')
  await queue
  expect(sent).toBe(true)
  expect(f.state.attempts).toBe(1)
  expect(f.warnings).toEqual([
    {
      id: task.id,
      warning: { key: 'errors.capture_turn_checkpoint', error: 'Git snapshot failed' },
    },
  ])
})

test('queue never bypasses a lost acknowledgement, catalog error, host switch, moved checkout or replacement turn', async () => {
  for (const cause of ['transport', 'catalog', 'connection', 'checkout', 'replacement']) {
    const f = failedCapture()
    if (cause === 'catalog') f.state.failCatalog = true
    const queue = f.finish()
    if (cause !== 'catalog') await f.started
    if (cause === 'transport') f.state.transport = true
    if (cause === 'connection') f.coordinator.setClient(null)
    if (cause === 'checkout')
      f.state.session = { ...task, workspace: { ...linked, path: '/other' } }
    if (cause === 'replacement')
      f.state.session = { ...task, turns: [{ ...task.turns[0]!, id: 'another' }] }
    f.release()
    await expect(queue).rejects.toThrow()
    expect(f.warnings).toEqual([])
  }
})

test('a completed turn cannot be replaced before the first hydration', async () => {
  const next = { ...task, turns: [{ ...task.turns[0]!, id: 'other' }] }
  const { captures, settled } = setup(next, next, task)
  await expect(settled).rejects.toThrow('original turn or checkout changed')
  expect(captures).toEqual([])
})
