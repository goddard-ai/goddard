import { expect, test } from 'bun:test'
import { readComposerPreferences, type WakuClient } from '@waku/client'
import { type LandingResolution, type OwnerDelivery } from './auto-resolve-landing'
import { startSyncResolution } from './auto-resolve-sync'
import { newTask } from './new-task'
import { claimRemoteGitOwner } from './remote-git-owner'
import { pendingGitOperation } from './git-operation'

function fixture() {
  const checkout = JSON.stringify(['east', '/wt'])
  const key = 'goddard.one.legacy-landing:' + checkout
  const data = new Map<string, string>()
  const storage = {
    get length() {
      return data.size
    },
    key: (i: number) => Array.from(data.keys())[i] ?? null,
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => data.set(k, v),
    removeItem: (k: string) => data.delete(k),
  } as unknown as Storage
  expect(claimRemoteGitOwner(storage, checkout, 'ssh')).toBe('ready')
  const task = newTask('project')
  task.workspace = { kind: 'worktree', path: '/wt', name: 'topic', baseBranch: 'main' }
  task.messages = [{ id: 'existing' } as (typeof task.messages)[number]]
  const sessions = [task]
  const record = JSON.stringify({
    taskId: task.id,
    marker: 'attempt',
    conflict: { base: 'main', in_progress: 'rebase', files: ['file'] },
  })
  data.set(key, record)
  const state = { head: 'stopped', active: true, loseAck: false, disconnect: () => {} }
  const sent: string[] = []
  const queued: string[] = []
  const calls: string[] = []
  const client = {
    connected: true,
    subscribeConnectionState(callback: (state: string) => void) {
      state.disconnect = () => callback('disconnected')
      return () => {}
    },
    async request(command: any, id?: string) {
      calls.push(command.operation?.type ?? command.type)
      switch (command.type) {
        case 'hydrateSession':
          return { type: 'session', session: sessions.find((row) => row.id === command.sessionId) }
        case 'loadTaskState':
          return {
            type: 'taskState',
            projects: [
              { id: 'project', path: '/repo' },
              { id: 'fresh', path: '/wt' },
            ],
            sessions,
          }
        case 'saveTaskState':
          sessions.push(command.sessions[0])
          return { type: 'taskStateSaved', sessions: command.sessions }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'running' }
        case 'workspace':
          expect(command.operation.cwd).toBe('/wt')
          if (command.operation.type === 'inspectBranchMetadata')
            return {
              type: 'workspace',
              result: {
                type: 'branchMetadata',
                snapshot: { current: null, detached_head: state.head },
              },
            }
          return { type: 'workspace', result: { type: 'ack' } }
        case 'promptWithConfiguration':
          expect(command.prompt).toContain('Then land the result')
          sent.push(id!)
          if (state.loseAck) throw new Error('offline')
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const scope = {
    client,
    daemon: 'east',
    remoteOwner: 'ssh',
    cwd: '/wt',
    current: () => state.active,
  }
  const recovery: LandingResolution = {
    scope,
    target: { cwd: '/wt' },
    landingTaskId: task.id,
    historyGeneration: 0,
    incognito: false,
    attempt: { record },
  }
  const delivery: OwnerDelivery = {
    freshFallback: true,
    queue: () => ({
      allowsComposerSend: (_, owner) => owner === client,
      async enqueue(owner, text) {
        expect(text).toContain('git rebase --continue')
        queued.push(owner.id)
        return 'message'
      },
    }),
    observe: async () => {},
  }
  const run = () =>
    startSyncResolution(
      recovery,
      storage,
      readComposerPreferences(null, 'east'),
      () => {},
      delivery,
    )
  return {
    run,
    task,
    sessions,
    sent,
    queued,
    state,
    delivery,
    calls,
    checkout,
    pending: () => data.has(key),
  }
}

test('landing preference sends to the started owner and only acknowledges confirmed delivery', async () => {
  const f = fixture()
  await f.run()
  expect(f.sent).toEqual([f.task.id])
  expect(f.calls).not.toContain('saveTaskState')
  expect(f.pending()).toBeFalse()
  await expect(f.run()).rejects.toThrow('changed')
  expect(f.sent).toHaveLength(1)
})

test('a running owner gets one queued follow-up without a new task or direct prompt', async () => {
  const f = fixture()
  f.task.status = 'working'
  await f.run()
  expect(f.queued).toEqual([f.task.id])
  expect(f.sent).toHaveLength(0)
  expect(f.calls).not.toContain('saveTaskState')
  expect(f.pending()).toBeFalse()
})

test('a quarantined owner falls back to another started task on the same worktree', async () => {
  const f = fixture()
  f.task.quarantined = true
  f.sessions.push({ ...f.task, id: 'other', quarantined: false })
  await f.run()
  expect(f.sent).toEqual(['other'])
})

test('only the broader preference permits a fresh task when no started owner exists', async () => {
  const f = fixture()
  f.task.messages = []
  f.delivery.freshFallback = false
  await expect(f.run()).rejects.toThrow('No started task')
  expect(f.pending()).toBeTrue()
  expect(f.sessions).toHaveLength(1)
  f.delivery.freshFallback = true
  await f.run()
  expect(f.sent).toEqual([f.sessions[1]!.id])
  expect(f.sessions[1]!.workspace?.kind).toBe('local')
})

test('HEAD changes, reconnects and uncertain delivery retain manual recovery', async () => {
  for (const mode of ['head', 'connection', 'ack']) {
    const f = fixture()
    f.delivery.observe = async () => {
      if (mode === 'head') f.state.head = 'changed'
      if (mode === 'connection') f.state.disconnect()
      if (mode === 'ack') f.state.loseAck = true
    }
    await expect(f.run()).rejects.toThrow()
    expect(f.sent).toHaveLength(mode === 'ack' ? 1 : 0)
    expect(f.pending()).toBeTrue()
    expect(pendingGitOperation(f.checkout)).toBeUndefined()
  }
})
