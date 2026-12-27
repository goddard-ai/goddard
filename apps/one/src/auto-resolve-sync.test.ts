import { expect, test } from 'bun:test'
import { readComposerPreferences, type AgentSession, type WakuClient } from '@waku/client'
import type { OwnerDelivery } from './auto-resolve-landing'
import { automaticResolution, startSyncResolution, type ResolutionTask } from './auto-resolve-sync'
import { pickerConflict, type SyncResolution } from './palette-sync'
import { capturePaletteCheckout } from './palette-git'
import { claimRemoteGitOwner } from './remote-git-owner'
import { pendingGitOperation } from './git-operation'

function fixture(kind: 'merge' | 'rebase' = 'rebase', remote = false, destination?: string) {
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
  const daemon = remote ? 'remote' : 'local'
  const checkout = JSON.stringify([daemon, '/base'])
  const key = 'goddard.one.pending-sync:' + checkout
  if (remote) expect(claimRemoteGitOwner(storage, checkout, 'ssh')).toBe('ready')
  const record = JSON.stringify({
    attempt: 'attempt',
    target: destination
      ? { branch: 'main', original: 'old', destination, taskId: 'a' }
      : { branch: 'main', upstream: 'origin/main' },
    picker: destination ? undefined : '/task',
    conflict: { in_progress: kind, files: ['file'] },
    stoppedHead: kind === 'rebase' ? 'detached' : undefined,
  })
  storage.setItem(key, record)
  const calls: string[] = []
  const prompts: any[] = []
  const state = {
    current: true,
    head: 'detached',
    path: '/base',
    loseAck: false,
    blockSecond: false,
    afterSave: () => {},
    disconnect: () => {},
  }
  const linked = ['a', 'b'].map(
    (id) =>
      ({
        id,
        project_id: 'original',
        metadata_revision: 5,
        workspace: { kind: 'worktree', branch: 'main', path: '/base', baseBranch: 'old' },
      }) as AgentSession,
  )
  const matches = capturePaletteCheckout(linked[0]!, '/project')
  let expectedBase: string | undefined
  const edits: string[] = []
  let saved: AgentSession | undefined
  let resolution: ResolutionTask | undefined
  const client = {
    connected: true,
    subscribeConnectionState(fn: (state: string) => void) {
      state.disconnect = () => fn('disconnected')
      return () => {}
    },
    async request(command: any, taskId?: string) {
      calls.push(command.operation?.type ?? command.type)
      switch (command.type) {
        case 'workspace':
          expect(command.operation.cwd).toBe('/base')
          if (command.operation.type === 'inspectBranchMetadata')
            return {
              type: 'workspace',
              result: {
                type: 'branchMetadata',
                snapshot: {
                  current: kind === 'merge' ? 'main' : null,
                  detached_head: kind === 'merge' ? null : state.head,
                },
              },
            }
          return { type: 'workspace', result: { type: 'ack' } }
        case 'loadTaskState':
          return {
            type: 'taskState',
            projects: [{ id: 'base-project', path: state.path }],
            sessions: linked,
          }
        case 'applySidebarIntent': {
          const { id, edit } = command.intent.edit
          edits.push(id)
          if (state.blockSecond && id === 'b')
            return { type: 'sidebarIntent', result: { type: 'blocked' } }
          const session = linked.find((row) => row.id === id)!
          session.workspace = edit.workspace
          return { type: 'sidebarIntent', result: { type: 'task', session } }
        }
        case 'saveTaskState':
          saved = command.sessions[0]
          state.afterSave()
          return { type: 'taskStateSaved', sessions: [saved] }
        case 'hydrateSession':
          return {
            type: 'session',
            session: saved ?? linked.find((task) => task.id === command.sessionId),
          }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'runtime' }
        case 'promptWithConfiguration':
          prompts.push({ ...command, taskId })
          if (state.loseAck) throw new Error('offline')
          return { type: 'ack' }
        default:
          throw new Error(command.type)
      }
    },
  } as unknown as WakuClient
  const scope = {
    client,
    daemon,
    cwd: destination ? '/base' : '/task',
    current: () => state.current && matches(linked[0], '/project', expectedBase),
    remoteOwner: remote ? 'ssh' : undefined,
  }
  const recovery: SyncResolution = destination
    ? {
        scope,
        checkout,
        record,
        target: { cwd: '/base' },
        baseTaskId: 'a',
        destination,
        acceptBase: (base) => {
          expectedBase = base
        },
      }
    : pickerConflict(scope, '/base', storage)!
  const prefs = { ...readComposerPreferences(null, daemon), lastModel: 'chosen' }
  return {
    state,
    calls,
    edits,
    linked,
    prompts,
    checkout,
    task: () => resolution?.task,
    pending: () => storage.getItem(key),
    run: (owner?: OwnerDelivery, locale?: 'ja' | 'zh-CN') =>
      startSyncResolution(
        recovery,
        storage,
        prefs,
        (value) => {
          resolution = value
        },
        owner,
        locale,
      ),
  }
}

test('automatic sync resolution is opt-in and never triggered by a restored journal', () => {
  expect(automaticResolution(false, 'new')).toBeFalse()
  expect(automaticResolution(true, 'saved')).toBeFalse()
  expect(automaticResolution(true, 'new')).toBeTrue()
})

for (const kind of ['merge', 'rebase'] as const)
  test('starts one fresh checkout-local task for ' + kind, async () => {
    const f = fixture(kind, kind === 'merge')
    await f.run()
    const task = f.task()!
    expect(task).toMatchObject({
      project_id: 'base-project',
      workspace: { kind: 'local' },
      model: 'chosen',
    })
    expect(f.prompts).toHaveLength(1)
    expect(f.prompts[0]).toMatchObject({
      taskId: task.id,
      messageId: task.messages[0]!.id,
      turnId: task.turns[0]!.id,
      attachments: [],
    })
    expect(f.prompts[0].prompt).toBe(task.messages[0]!.content)
    expect(f.prompts[0].prompt).toContain(
      kind === 'merge' ? 'complete the merge' : 'continue the rebase',
    )
    expect(f.pending()).toBeNull()
    await expect(f.run()).rejects.toThrow('changed')
    expect(f.prompts).toHaveLength(1)
  })

test('a stale conflict cannot create a task or reuse a project draft', async () => {
  const f = fixture()
  f.state.head = 'changed'
  await expect(f.run()).rejects.toThrow('no longer matches')
  expect(f.calls).toEqual(['inspectBranchMetadata'])
  expect(f.pending()).not.toBeNull()
})

test('rechecks checkout, navigation, connection and stopped HEAD before sending', async () => {
  for (const change of ['project', 'selection', 'disconnect', 'head']) {
    const f = fixture()
    f.state.afterSave = () => {
      if (change === 'project') f.state.path = '/other'
      if (change === 'selection') f.state.current = false
      if (change === 'disconnect') f.state.disconnect()
      if (change === 'head') f.state.head = 'other'
    }
    await expect(f.run()).rejects.toThrow()
    expect(f.prompts).toHaveLength(0)
    expect(f.pending()).not.toBeNull()
    expect(pendingGitOperation(f.checkout)).toBeUndefined()
  }
})

test('a lost acknowledgement retains the recovery record and saved task without resending', async () => {
  const f = fixture()
  f.state.loseAck = true
  await expect(f.run()).rejects.toThrow('may have been accepted')
  expect(f.task()?.id).toBe(f.prompts[0].taskId)
  expect(f.prompts).toHaveLength(1)
  expect(f.pending()).not.toBeNull()
  expect(pendingGitOperation(f.checkout)).toBeUndefined()
})

test('a remote base change updates every linked task before starting the resolution task', async () => {
  const f = fixture('rebase', true, 'dev')
  await f.run()
  expect(f.edits).toEqual(['a', 'b'])
  expect(f.linked.map((task) => task.workspace)).toMatchObject([
    { baseBranch: 'dev' },
    { baseBranch: 'dev' },
  ])
  expect(f.calls.lastIndexOf('applySidebarIntent')).toBeLessThan(f.calls.indexOf('saveTaskState'))
  expect(f.prompts[0].prompt).toContain('onto `dev`')
  expect(f.task()?.workspace).toEqual({ kind: 'local' })
  expect(f.pending()).toBeNull()
})

test('partial base saves retain manual recovery and never start an automatic task', async () => {
  const f = fixture('rebase', false, 'dev')
  f.state.blockSecond = true
  await expect(f.run()).rejects.toThrow('save the new worktree base')
  expect(JSON.parse(f.pending()!).resolvingBase).toBeTrue()
  expect(f.calls).not.toContain('saveTaskState')
  expect(f.prompts).toHaveLength(0)
  expect(pendingGitOperation(f.checkout)).toBeUndefined()
})

test('a conflict rebasing onto the current base needs no metadata edits', async () => {
  const f = fixture('rebase', false, 'old')
  await f.run()
  expect(f.edits).toEqual([])
  expect(f.prompts[0].prompt).toContain('onto `old`')
  expect(f.pending()).toBeNull()
})

test('an unrelated base change during activation stops before sending', async () => {
  const f = fixture('rebase', false, 'dev')
  f.state.afterSave = () => {
    const workspace = f.linked[0]!.workspace
    if (workspace?.kind === 'worktree') workspace.baseBranch = 'other'
  }
  await expect(f.run()).rejects.toThrow('changed')
  expect(f.prompts).toHaveLength(0)
  expect(f.pending()).not.toBeNull()
})

test('a base change queues resolution with the busy owner before considering a new chat', async () => {
  const f = fixture('rebase', true, 'dev')
  const task = f.linked[0]!
  task.turns = []
  task.messages = [{ id: 'existing' } as (typeof task.messages)[number]]
  task.status = 'working'
  const queued: string[] = []
  await f.run({
    freshFallback: true,
    queue: () => ({
      allowsComposerSend: () => true,
      async enqueue(owner, prompt) {
        expect(f.edits).toEqual(['a', 'b'])
        expect(prompt).toContain('onto `dev`')
        queued.push(owner.id)
        return 'message'
      },
    }),
    observe: async () => {},
  })
  expect(queued).toEqual(['a'])
  expect(f.calls).not.toContain('saveTaskState')
  expect(f.pending()).toBeNull()
})

test('automatic recovery sends the same localized instructions the new task records', async () => {
  const pull = fixture('merge', true)
  await pull.run(undefined, 'ja')
  expect(pull.prompts[0].prompt).toContain('このリポジトリでの `git pull` マージ')
  expect(pull.prompts[0].prompt).toBe(pull.task()!.messages[0]!.content)
  const change = fixture('rebase', false, 'dev')
  await change.run(undefined, 'zh-CN')
  expect(change.prompts[0].prompt).toContain('此工作区变基到 `dev`')
  expect(change.prompts[0].prompt).toBe(change.task()!.messages[0]!.content)
  expect(change.prompts[0].prompt).not.toContain('merge --ff-only')
})
