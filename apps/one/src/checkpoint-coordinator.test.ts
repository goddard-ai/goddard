import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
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

function setup(hydrated: object, listed: object) {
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
  coordinator.observe([task as unknown as AgentSession])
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
    turn_count: 2, git_ref: 'refs/fixture', status: 'ready',
    files: [{ path: 'file', additions: 1, deletions: 0 }], additions: 1, deletions: 0, created_at: 0,
  }
  const captured = Promise.withResolvers<{ type: string; result: { type: string; checkpoint: typeof checkpoint } }>()
  const coordinator = createCheckpointCoordinator()
  coordinator.setClient({
    async request(command: { type: string }) {
      if (command.type === 'hydrateSession') return { type: 'session', session: task }
      if (command.type === 'loadTaskState') return {
        type: 'taskState', projects: [{ id: 'project', path: '/primary' }], sessions: [task],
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
    turnId: 'turn', historyGeneration: 3, cwd: '/linked', checkpoint,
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
          sessions: [task],
        }
      captured.push(command.operation.identity.turn_id)
      return { type: 'workspace', result: { type: 'checkpoint' } }
    },
  } as unknown as WakuClient)
  function finish() {
    coordinator.observe([{ ...task, status: 'working' } as unknown as AgentSession])
    coordinator.observe([task as unknown as AgentSession])
    return coordinator.ensure(task.id)
  }
  const first = finish()
  const second = finish()
  pending[0]!({ type: 'session', session: task })
  await expect(first).rejects.toThrow()
  pending[1]!({
    type: 'session',
    session: { ...task, turns: [{ id: 'next', turn_count: 3, status: 'completed' }] },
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
  for (const [loaded, listed] of [[temporary, task], [task, temporary]] as const) {
    const { captures, settled } = setup(loaded, listed)
    await settled
    expect(captures).toEqual([])
  }
  const coordinator = createCheckpointCoordinator()
  const calls: unknown[] = []
  coordinator.setClient({ request: async (command: unknown) => calls.push(command) } as unknown as WakuClient)
  coordinator.observe([{ ...temporary, status: 'working' } as unknown as AgentSession])
  coordinator.observe([temporary as unknown as AgentSession])
  await coordinator.ensure(task.id)
  expect(calls).toEqual([])
})
