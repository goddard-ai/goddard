import { existingCheckoutReply } from './existing-checkout.fixture'
import { expect, test } from 'bun:test'
import { readComposerPreferences, type WakuClient } from '@waku/client'
import { type LandingResolution, type OwnerDelivery } from './auto-resolve-landing'
import { startSyncResolution } from './auto-resolve-sync'
import { remindAfterLanding } from './landing-commit-reminder'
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
  const state = {
    reminder: false,
    reminderText: "Commit your changes if you haven't already",
    dirty: true,
    head: 'stopped',
    localPath: '/wt',
    inspect: () => {},
    active: true,
    loseAck: false,
    disconnect: () => {},
  }
  const sent: string[] = []
  const queued: string[] = []
  const queuedPrompts: string[] = []
  const calls: string[] = []
  const client = {
    connected: true,
    subscribeConnectionState(callback: (state: string) => void) {
      state.disconnect = () => callback('disconnected')
      return () => {}
    },
    async request(command: any, id?: string) {
      const checkout = existingCheckoutReply(command)
      if (checkout) return checkout
      calls.push(command.operation?.type ?? command.type)
      switch (command.type) {
        case 'hydrateSession':
          return { type: 'session', session: sessions.find((row) => row.id === command.sessionId) }
        case 'loadTaskState':
          return {
            type: 'taskState',
            projects: [
              { id: 'project', path: '/repo' },
              { id: 'fresh', path: state.localPath },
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
          if (command.operation.type === 'inspectBranchMetadata') state.inspect()
          if (command.operation.type === 'inspectCheckoutStatus') {
            expect(command.operation.base).toBeNull()
            expect(id).toBe(task.id)
            return {
              type: 'workspace',
              result: { type: 'checkoutStatus', status: { uncommitted_changes: state.dirty } },
            }
          }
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
          if (state.reminder)
            expect(command.prompt).toBe(state.reminderText)
          else expect(command.prompt).toContain('Then land the result')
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
        if (state.reminder) expect(text).toBe(state.reminderText)
        else expect(text).toContain('git rebase --continue')
        queuedPrompts.push(text)
        queued.push(owner.id)
        return 'message'
      },
    }),
    observe: async () => {},
  }
  const run = (locale?: 'ja' | 'zh-CN') =>
    startSyncResolution(
      recovery,
      storage,
      readComposerPreferences(null, 'east'),
      () => {},
      delivery,
      locale,
    )
  return {
    run,
    remind: (locale?: 'ja' | 'zh-CN') => {
      state.reminder = true
      data.delete(key)
      return remindAfterLanding(recovery, storage, delivery, locale)
    },
    task,
    sessions,
    sent,
    queued,
    queuedPrompts,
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

test('an ownership change during the final Git read blocks both delivery paths', async () => {
  for (const busy of [true, false]) {
    for (const change of ['adopted', 'borrowed', 'quarantined', 'status', 'history']) {
      const f = fixture()
      if (busy) f.task.status = 'working'
      let reads = 0
      f.state.inspect = () => {
        if (++reads !== 2) return
        const workspace = f.task.workspace
        if (workspace?.kind !== 'worktree') throw new Error('Missing worktree')
        f.sessions[0] = {
          ...f.task,
          workspace: {
            ...workspace,
            adoptedBy: change === 'adopted' ? 'successor' : null,
            borrowed: change === 'borrowed',
          },
          quarantined: change === 'quarantined',
          history_generation: change === 'history' ? 1 : 0,
          status: change === 'status' ? (busy ? 'idle' : 'working') : f.task.status,
        }
      }
      await expect(f.run()).rejects.toThrow()
      expect(reads).toBe(2)
      expect(f.sent).toEqual([])
      expect(f.queued).toEqual([])
      expect(f.pending()).toBeTrue()
      expect(pendingGitOperation(f.checkout)).toBeUndefined()
    }
  }
})

test('a local fallback must still point at the conflicted directory after attachment', async () => {
  const f = fixture()
  f.task.quarantined = true
  f.sessions.push({
    ...f.task,
    id: 'other',
    project_id: 'fresh',
    quarantined: false,
    workspace: { kind: 'local' },
  })
  f.delivery.observe = async () => {
    f.state.localPath = '/elsewhere'
  }
  await expect(f.run()).rejects.toThrow('owner changed')
  expect(f.sent).toEqual([])
  expect(f.pending()).toBeTrue()
})

test('skip a commit reminder if the owner reports the commit during attachment', async () => {
  const f = fixture()
  f.task.messages[0]!.content = 'Finished.'
  f.delivery.observe = async () => {
    f.task.messages[0]!.content = 'Committed as abcdef1'
  }
  await expect(f.remind()).rejects.toThrow('owner changed')
  expect(f.sent).toEqual([])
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

test('a dirty worktree gets one commit prompt in the existing chat or follow-up queue', async () => {
  for (const busy of [true, false]) {
    const f = fixture()
    f.task.messages[0]!.content = 'Finished.'
    if (busy) f.task.status = 'working'
    expect(await f.remind()).toBeTrue()
    expect(f.sent).toEqual(busy ? [] : [f.task.id])
    expect(f.queued).toEqual(busy ? [f.task.id] : [])
    expect(f.calls[0]).toBe('inspectCheckoutStatus')
    expect(f.calls).not.toContain('saveTaskState')
    expect(pendingGitOperation(f.checkout)).toBeUndefined()
  }
})

test('skip clean checkouts, unavailable owners and a checkout cleaned during attachment', async () => {
  for (const mode of ['clean', 'unstarted', 'cleaned', 'changed']) {
    const f = fixture()
    f.task.messages[0]!.content = 'Finished.'
    if (mode === 'clean') f.state.dirty = false
    if (mode === 'unstarted') f.task.messages = []
    if (mode === 'changed') f.task.history_generation = 1
    if (mode === 'cleaned')
      f.delivery.observe = async () => {
        f.state.dirty = false
      }
    if (mode === 'changed' || mode === 'cleaned') await expect(f.remind()).rejects.toThrow()
    else expect(await f.remind()).toBeFalse()
    if (mode === 'clean') expect(f.calls).toEqual(['inspectCheckoutStatus'])
    expect(f.sent).toEqual([])
    expect(f.queued).toEqual([])
    expect(pendingGitOperation(f.checkout)).toBeUndefined()
  }
})

test('commit reminders check the last visible message, expanding atoms and excluding UUIDs', async () => {
  for (const [content, payload, send] of [
    ['Committed as ABCDEF1', '', false],
    ['\uFFF9session:abcdef1\uFFFA', 'session 00000000-1111-2222-3333-444444444444', true],
    ['\uFFF9paste\uFFFA', 'git show abc1234', false],
    ['abc123', '', true],
    ['landed', '', false],
  ] as const) {
    const f = fixture()
    const last = f.task.messages[0]!
    last.content = 'provider context abcdef1'
    last.display_content = content
    last.atoms = [{ label: 'chip', payload }]
    if (content === 'landed')
      last.notice = {
        type: 'landed',
        base: 'main',
        commits: [
          {
            sha: 'abc1234',
            short_sha: 'abc1234',
            subject: 'Change',
            body: '',
            author: '',
            author_email: '',
            authored_at: 0,
            additions: 1,
            deletions: 0,
          },
        ],
        ahead: 1,
      }
    expect(await f.remind()).toBe(send)
    expect(f.sent.length).toBe(send ? 1 : 0)
  }
})

test('a task opened directly on the worktree is eligible but the parent project is not', async () => {
  const f = fixture()
  f.task.quarantined = true
  f.task.messages[0]!.content = 'Finished.'
  for (const project of ['project', 'fresh']) {
    f.sessions.push({
      ...f.task,
      id: project,
      project_id: project,
      quarantined: false,
      workspace: { kind: 'local' },
    })
  }
  expect(await f.remind()).toBeTrue()
  expect(f.sent).toEqual(['fresh'])
})

test('automatic landing recovery queues the localized landing instructions on the running owner', async () => {
  const f = fixture()
  f.task.status = 'working'
  await f.run('ja')
  expect(f.queuedPrompts).toHaveLength(1)
  expect(f.queuedPrompts[0]).toContain('このワークツリーの `main`')
  expect(f.queuedPrompts[0]).toContain('git -C <path> merge --ff-only HEAD')
  expect(f.pending()).toBeFalse()
})

test('commit reminders use the app language for both immediate and queued delivery', async () => {
  for (const busy of [true, false]) {
    const f = fixture()
    f.task.messages[0]!.content = 'Finished.'
    if (busy) f.task.status = 'working'
    f.state.reminderText = 'まだコミットしていない場合は、変更をコミットしてください'
    expect(await f.remind('ja')).toBeTrue()
    expect(f.queuedPrompts).toEqual(busy ? [f.state.reminderText] : [])
    expect(f.sent).toEqual(busy ? [] : [f.task.id])
  }
})
