import { test, expect } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { landTask, landingProgress } from './landing-command'
import { legacyConflict } from './git-landing-recovery'

const id = '00000000-1111-2222-3333-444444444444'
function fixture() {
  const task = {
    id: 'a',
    workspace: { kind: 'worktree', path: '/wt', baseBranch: 'main', branch: 'topic' },
    history_generation: 4,
  } as AgentSession
  const data = new Map<string, string>()
  const storage = {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => data.set(key, value),
    removeItem: (key: string) => data.delete(key),
  } as unknown as Storage
  const state = { latest: task, active: true, queued: false, canceled: false, owner: task.id }
  const writes: any[] = []
  const job = () => ({
    id,
    queueId: 'queue',
    sequence: 1,
    kind: 'land',
    taskId: state.owner,
    cwd: '/wt',
    base: 'main',
    strategy: 'rebase',
    state: state.canceled ? 'canceled' : state.queued ? 'queued' : 'finished',
    position: 2,
    result: state.queued
      ? null
      : { type: 'land', outcome: { landed: { base: 'main', commits: [], ahead: 1 } } },
  })
  const client = {
    connected: true,
    landingQueueAvailable: true,
    landingReceiptsAvailable: true,
    subscribeLandingQueue() {},
    subscribeConnectionState() {},
    createOperationId: () => id,
    async request(payload: any, taskId?: string) {
      if (payload.type === 'loadTaskState') return { type: 'taskState', sessions: [state.latest] }
      if (payload.type === 'saveLandingReceipt') {
        writes.push({ payload, taskId })
        return { type: 'ack' }
      }
      const operation = payload.operation
      const reply = (result: unknown) => ({ type: 'workspace', result })
      switch (operation.type) {
        case 'landingQueue':
        case 'landingSnapshot':
          return reply({
            type: 'landingQueue',
            snapshot: {
              queueId: 'queue',
              epoch: 'epoch',
              revision: state.canceled ? 3 : writes.length ? 2 : 1,
              jobs: writes.length ? [job()] : [],
            },
          })
        case 'startLanding':
          writes.push({ operation, taskId })
          return reply({ type: 'landingJob', job: job() })
        case 'cancelQueuedLanding':
          writes.push({ operation, taskId })
          state.canceled = true
          return reply({ type: 'landingCanceled', outcome: 'canceled' })
        case 'land':
          writes.push({ operation, taskId })
          return reply({
            type: 'land',
            outcome: { conflict: { base: 'main', in_progress: 'rebase', files: ['a.ts'] } },
          })
        default:
          throw new Error(operation.type)
      }
    },
  }
  const owner = client as unknown as WakuClient
  const progress = landingProgress(owner, task)
  const run = () =>
    landTask(
      owner,
      task,
      'east',
      storage,
      () => state.active,
      () => {},
      () => {},
    )
  return { client, state, progress, run, writes, data, task, owner }
}
test('palette landing uses one task-scoped id for queue admission and transcript receipt', async () => {
  const f = fixture()
  expect(await f.run()).toBe(false)
  expect(f.writes).toHaveLength(2)
  expect(f.writes[0]).toEqual({
    taskId: 'a',
    operation: { type: 'startLanding', id, cwd: '/wt', base: 'main', strategy: 'rebase' },
  })
  expect(f.writes[1]).toMatchObject({
    taskId: 'a',
    payload: {
      type: 'saveLandingReceipt',
      historyGeneration: 4,
      receipt: { id, notice: { type: 'landed', base: 'main' } },
    },
  })
  expect(f.progress.message?.id).toBe(id)
  expect(f.data.size).toBe(0)
  expect(landingProgress(f.owner, { ...f.task, history_generation: 5 }).message).toBeNull()
})
test('queued transcript action cancels the admitted landing without producing a success receipt', async () => {
  const f = fixture()
  f.state.queued = true
  const pending = f.run()
  await Bun.sleep(0)
  expect(f.progress.message?.content).toBe('Queued · #2')
  expect(f.progress.cancel).toBeFunction()
  f.progress.cancel?.()
  expect(await pending).toBe(false)
  expect(f.writes[1]).toEqual({ taskId: 'a', operation: { type: 'cancelQueuedLanding', id } })
  expect(f.progress.cancel).toBeNull()
  expect(f.progress.message?.content).toBe('Landing canceled')
})
test('legacy conflict can be resumed from the owning Git panel and cannot be dispatched twice', async () => {
  const f = fixture()
  f.client.landingQueueAvailable = false
  expect(await f.run()).toBe(true)
  const raw = f.data.get('goddard.one.legacy-landing:["east","/wt"]')!
  expect(legacyConflict(raw, 'a')?.files).toEqual(['a.ts'])
  expect(legacyConflict(raw, 'other')).toBeNull()
  await expect(f.run()).rejects.toThrow('pending landing')
  expect(f.writes).toHaveLength(1)
})
test('changed worktree, archived task or navigation blocks landing before admission', async () => {
  const f = fixture()
  f.state.latest = {
    ...f.task,
    workspace: { ...f.task.workspace, baseBranch: 'other' } as AgentSession['workspace'],
  }
  await expect(f.run()).rejects.toThrow('worktree task changed')
  f.state.latest = { ...f.task, archived_at: 1 }
  await expect(f.run()).rejects.toThrow('worktree task changed')
  f.state.latest = f.task
  f.state.active = false
  await expect(f.run()).rejects.toThrow('worktree task changed')
  expect(f.writes).toHaveLength(0)
})

test('joining a different task landing never claims its receipt or cancel button', async () => {
  const f = fixture()
  f.state.owner = 'other'
  expect(await f.run()).toBe(true)
  expect(f.writes).toHaveLength(1)
  expect(f.progress.message).toBeNull()
  expect(f.progress.cancel).toBeNull()
})
