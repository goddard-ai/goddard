import { subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { landingFollowUp } from './landing-follow-up'
import { landingReceipts } from './landing-receipt'
import { landingMessage } from './landing-message'
import { prepareLandingResolution, type LandingResolution } from './auto-resolve-landing'
import { test, expect } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import { landTask, landingProgress, resumeLandingProgress } from './landing-command'
import { paletteGit } from './palette-git'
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
  const state = { legacySuccess: false, lookupFails: false, latest: task, cwd: '/wt', root: '/wt', active: true, already: false, conflict: false, queued: false, running: false, canceled: false, owner: task.id }
  let notify = () => {}
  const related: AgentSession[] = []
  const writes: any[] = []
  const job = () => ({
    id,
    queueId: 'queue',
    sequence: 1,
    kind: 'land',
    taskId: state.owner,
    cwd: state.cwd,
    base: 'main',
    strategy: 'rebase',
    state: state.canceled ? 'canceled' : state.queued ? 'queued' : state.running ? 'running' : 'finished',
    position: 2,
    result: state.queued || state.running
      ? null
      : state.already
      ? { type: 'land', outcome: { alreadyLanded: { base: 'main' } } }
      : state.conflict
      ? { type: 'land', outcome: { conflict: { base: 'main', in_progress: 'rebase', files: ['a.ts'] } } }
      : { type: 'land', outcome: { landed: { base: 'main', commits: [], ahead: 1 } } },
  })
  const client = {
    connected: true,
    landingQueueAvailable: true,
    landingReceiptsAvailable: true,
    subscribeLandingQueue(listener: (queue: string, version: number) => void) {
      notify = () => listener('queue', 3)
    },
    subscribeConnectionState() { return () => {} },
    createOperationId: () => id,
    async request(payload: any, taskId?: string) {
      if (payload.type === 'loadTaskState') return { type: 'taskState', projects: [], sessions: [state.latest, ...related] }
      if (payload.type === 'saveLandingReceipt') {
        writes.push({ payload, taskId })
        return { type: 'ack' }
      }
      const operation = payload.operation
      const reply = (result: unknown) => ({ type: 'workspace', result })
      switch (operation.type) {
        case 'listRepoBranches':
          if (state.lookupFails) throw new Error('Offline')
          return reply({ type: 'repoBranches', entries: [
            { name: 'main', remote: 'origin', checkedOutIn: '/remote' },
            { name: 'other', checkedOutIn: '/other' },
            { name: 'main', checkedOutIn: '/base' },
          ] })
        case 'inspectBranchMetadata':
          return reply({ type: 'branchMetadata', snapshot: { repository: state.root, current: null, detached_head: 'stopped' } })
        case 'landingJob':
          return reply({ type: 'landingJob', job: job() })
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
          if (state.legacySuccess) return reply(job().result)
          return reply({
            type: 'land',
            outcome: state.already ? { alreadyLanded: { base: 'main' } } : { conflict: { base: 'main', in_progress: 'rebase', files: ['a.ts'] } },
          })
        default:
          throw new Error(operation.type)
      }
    },
  }
  const owner = client as unknown as WakuClient
  const progress = landingProgress(owner, task)
  const run = (locale?: 'ja' | 'zh-CN') =>
    landTask(
      owner,
      task,
      'east',
      storage,
      () => state.active,
      () => {},
      () => {},
      undefined,
      undefined,
      locale,
    )
  return { client, state, progress, run, writes, data, task, owner, storage, related, notify: () => notify() }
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
test('palette landing persists related notices only on a receipt-capable daemon', async () => {
  for (const available of [false, true]) {
    const f = fixture()
    f.client.landingReceiptsAvailable = available
    f.related.push({ ...f.task, id: 'related', history_generation: 2 })
    await f.run()
    await Bun.sleep(0)
    const receipts = f.writes.filter(row => row.payload?.type === 'saveLandingReceipt')
    expect(receipts.map(row => [row.taskId, row.payload.historyGeneration])).toEqual(
      available ? [['a', 4], ['related', 2]] : [],
    )
    expect(f.data.size).toBe(0)
  }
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
  await Bun.sleep(0)
  expect(f.writes[1].payload).toMatchObject({
    type: 'saveLandingReceipt', settled: false, receipt: { id, content: 'Queued · #2' },
  })
  expect(f.writes[2]).toEqual({ taskId: 'a', operation: { type: 'cancelQueuedLanding', id } })
  expect(f.writes[3].payload).toMatchObject({
    type: 'saveLandingReceipt', settled: true, receipt: { id, content: 'Landing canceled' },
  })
  expect(f.data.size).toBe(0)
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

test('reopening a stopped landing from the palette does not submit another job', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  try {
    for (const queued of [false, true]) {
      const f = fixture()
      f.state.conflict = true
      f.client.landingQueueAvailable = queued
      if (queued) f.state.cwd = f.state.root = '/canonical/wt'
      f.task.detail_loaded = false
      Object.defineProperty(globalThis, 'localStorage', { value: f.storage, configurable: true })
      const opened: boolean[] = []
      const palette = () => paletteGit(
        f.task, f.owner, 'east', '/project', () => f.state.active,
        () => {}, (conflict, landing) => opened.push(!!landing && conflict), () => {},
      )
      await palette()!.land!.run()
      const stopped = palette()!
      expect(stopped.acknowledgeLanding).toBeFunction()
      expect(stopped.commit).toBeNull()
      expect(stopped.commands).toEqual([])
      await stopped.land!.run()
      expect(opened.filter(Boolean)).toHaveLength(2)
      expect(f.writes).toHaveLength(1)
      if (queued) {
        f.state.root = '/unrelated'
        await stopped.acknowledgeLanding!()
        expect([...f.data.keys()].some((key) => key.includes('landing-ack'))).toBeFalse()
        f.state.root = f.state.cwd
        await stopped.land!.run()
        expect(f.writes).toHaveLength(1)
      }
      f.state.active = false
      await stopped.acknowledgeLanding!()
      expect(palette()?.acknowledgeLanding).toBeFunction()
      f.state.active = true
      await stopped.acknowledgeLanding!()
      expect(palette()?.acknowledgeLanding).toBeNull()
      await stopped.land!.run()
      expect(opened.filter(Boolean)).toHaveLength(queued ? 3 : 2)
      expect(f.writes).toHaveLength(1)
    }
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})


test('only a fresh owned landing can dispatch and acknowledge automatic conflict resolution', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  try {
    for (const queued of [true, false]) {
      const f = fixture()
      f.state.conflict = true
      f.client.landingQueueAvailable = queued
      f.task.detail_loaded = false
      Object.defineProperty(globalThis, 'localStorage', { value: f.storage, configurable: true })
      const attempts: LandingResolution[] = []
      const palette = () => paletteGit(
        f.task, f.owner, 'east', '/project', () => f.state.active, () => {}, () => {}, () => {},
        undefined, undefined, (resolution) => {
          if ('landingTaskId' in resolution) attempts.push(resolution)
        },
      )
      await palette()!.land!.run()
      expect(attempts).toHaveLength(1)
      const attempt = attempts[0]!
      await palette()!.land!.run()
      expect(attempts).toHaveLength(1)
      await expect(prepareLandingResolution(attempt, f.storage, async () => {
        throw new Error('lost acknowledgement')
      })).rejects.toThrow('lost acknowledgement')
      expect(palette()!.acknowledgeLanding).toBeFunction()
      await prepareLandingResolution(attempt, f.storage, async (prompt, current, recheck) => {
        expect(prompt).toContain('Then land the result')
        expect(current()).toBeTrue()
        await recheck()
      })
      expect(palette()!.acknowledgeLanding).toBeNull()
      await expect(prepareLandingResolution(attempt, f.storage, async () => {})).rejects.toThrow('changed')
      expect(f.writes).toHaveLength(1)
    }
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original)
    else Reflect.deleteProperty(globalThis, 'localStorage')
  }
})

test('joining a job with another operation id never initiates automatic resolution', async () => {
  const f = fixture()
  f.state.conflict = true
  f.client.createOperationId = () => 'another'
  let attempts = 0
  await landTask(f.owner, f.task, 'east', f.storage, () => true, () => {}, () => {}, () => { attempts++ })
  expect(attempts).toBe(0)
})

test('only the original already-landed submission can request a commit reminder', async () => {
  for (const mode of ['legacy', 'queued', 'joined', 'landed', 'conflict']) {
    const f = fixture()
    f.client.landingQueueAvailable = mode !== 'legacy'
    f.state.already = mode !== 'landed' && mode !== 'conflict'
    f.state.conflict = mode === 'conflict'
    if (mode === 'joined') f.client.createOperationId = () => 'another'
    let reminders = 0
    await landTask(f.owner, f.task, 'east', f.storage, () => true, () => {}, () => {},
      undefined, () => { reminders++ })
    expect(landingFollowUp(f.owner).offer?.phase).toBe(mode === 'landed' ? 'push' : undefined)
    expect(reminders).toBe(mode === 'legacy' || mode === 'queued' ? 1 : 0)
  }
})

async function reopened() {
  const f = fixture()
  f.state.queued = true
  const journal = landingReceipts(
    { daemon: 'east', taskId: 'a', cwd: '/wt', historyGeneration: 4, incognito: false },
    f.storage,
  )
  journal.remember(id)
  await journal.startProgress(f.owner, landingMessage(id, 'Queued · #2'))
  const resume = (task = f.task) =>
    resumeLandingProgress(f.owner, task, 'east', f.storage, () => f.state.active)
  return { ...f, resume }
}

test('reopening a queued transcript restores cancellation without another admission', async () => {
  const f = await reopened()
  const stop = f.resume()
  await Bun.sleep(0)
  expect(f.progress.message?.content).toBe('Queued · #2')
  expect(f.progress.cancel).toBeFunction()
  f.progress.cancel?.()
  await Bun.sleep(0)
  expect(f.progress.cancel).toBeNull()
  expect(f.progress.message?.content).toBe('Landing canceled')
  expect(f.writes.map(row => row.operation?.type ?? row.payload.type)).toEqual([
    'saveLandingReceipt', 'cancelQueuedLanding', 'saveLandingReceipt',
  ])
  expect(f.writes[2].payload.settled).toBeTrue()
  expect(f.data.size).toBe(0)
  stop?.()
})

test('a restored job replaces its original progress row on completion', async () => {
  const f = await reopened()
  const views = watchBases(f.owner)
  const stop = f.resume()
  await Bun.sleep(0)
  const cancel = f.progress.cancel
  expect(views).toEqual([])
  f.state.queued = false
  f.notify()
  await Bun.sleep(0)
  cancel?.()
  expect(views).toEqual(['/base'])
  expect(f.progress.message?.notice?.type).toBe('landed')
  expect(f.progress.cancel).toBeNull()
  expect(f.writes).toHaveLength(2)
  expect(f.writes[1].payload).toMatchObject({
    type: 'saveLandingReceipt', settled: true, receipt: { id, notice: { type: 'landed' } },
  })
  expect(f.data.size).toBe(0)
  stop?.()
})

test('rewritten history, other tasks, checkout changes and stale callbacks cannot cancel', async () => {
  for (const mode of ['rewind', 'task', 'checkout', 'leave', 'unmount']) {
    const f = await reopened()
    if (mode === 'task') f.state.owner = 'other'
    if (mode === 'checkout') f.state.cwd = '/other'
    const stop = f.resume(mode === 'rewind' ? { ...f.task, history_generation: 5 } : f.task)
    await Bun.sleep(0)
    const cancel = f.progress.cancel
    if (mode === 'leave') f.state.active = false
    else if (mode !== 'unmount') expect(cancel).toBeNull()
    if (mode === 'unmount') stop?.()
    cancel?.()
    await Bun.sleep(0)
    expect(f.writes).toHaveLength(1)
    stop?.()
  }
})

test('a GPUI progress message can be settled after migration without creating another receipt', async () => {
  const f = fixture()
  f.writes.push({ operation: { type: 'priorAdmission' } })
  f.state.conflict = true
  const stop = resumeLandingProgress(f.owner, f.task, 'east', f.storage, () => true, id)
  await Bun.sleep(0)
  expect(f.writes).toHaveLength(2)
  expect(f.writes[1].payload).toMatchObject({ settled: true, receipt: { id } })
  expect(f.progress.message?.content).toContain('stopped midway')
  stop?.()
})

test('a queued checkout alias loses its cancel action when the daemon starts the job', async () => {
  const f = await reopened()
  f.state.root = f.state.cwd = '/canonical/wt'
  const stop = f.resume()
  await Bun.sleep(0)
  const cancel = f.progress.cancel
  expect(cancel).toBeFunction()
  f.state.queued = false
  f.state.running = true
  f.notify()
  await Bun.sleep(0)
  expect(f.progress.message?.content).toBe('Landing onto main…')
  expect(f.progress.cancel).toBeNull()
  cancel?.()
  expect(f.writes).toHaveLength(1)
  f.state.running = false
  f.state.already = true
  f.notify()
  await Bun.sleep(0)
  expect(f.progress.message?.content).toBe('main already contains every commit here')
  expect(f.writes[1].payload).toMatchObject({ settled: true, receipt: { id } })
  expect(f.data.size).toBe(0)
  stop?.()
})

function watchBases(client: WakuClient) {
  const refreshed: string[] = []
  for (const path of ['/remote', '/other', '/base'])
    subscribeWorkspaceInvalidation(client, path, () => refreshed.push(path), path)
  return refreshed
}

test('only a successful landing refreshes the local base checkout, even without tracking', async () => {
  for (const mode of ['queued', 'legacy', 'no-receipts', 'conflict', 'already', 'offline']) {
    const f = fixture()
    const views = watchBases(f.owner)
    f.client.landingQueueAvailable = mode !== 'legacy'
    f.client.landingReceiptsAvailable = mode !== 'no-receipts'
    f.state.legacySuccess = mode === 'legacy'
    f.state.conflict = mode === 'conflict'
    f.state.already = mode === 'already'
    f.state.lookupFails = mode === 'offline'
    expect(await f.run()).toBe(f.state.conflict)
    expect(views).toEqual(['queued', 'legacy', 'no-receipts'].includes(mode) ? ['/base'] : [])
    if (mode === 'offline') {
      expect(f.progress.message?.notice?.type).toBe('landed')
      expect(f.writes[1].payload.type).toBe('saveLandingReceipt')
    }
  }
})

test('a restored conflict refreshes the source worktree without touching the base', async () => {
  const f = await reopened()
  const views = watchBases(f.owner)
  subscribeWorkspaceInvalidation(f.owner, 'source', () => views.push('/wt'), '/wt')
  const stop = f.resume()
  await Bun.sleep(0)
  f.state.queued = false
  f.state.conflict = true
  f.notify()
  await Bun.sleep(0)
  expect(views).toEqual(['/wt'])
  stop?.()
})

test('localized landing success keeps the receipt ID and structured commit notice', async () => {
  const f = fixture()
  expect(await f.run('ja')).toBe(false)
  expect(f.progress.message?.content).toBe('main に取り込みました')
  expect(f.writes[1].payload).toMatchObject({
    type: 'saveLandingReceipt',
    receipt: { id, content: 'main に取り込みました', notice: { type: 'landed', base: 'main' } },
  })
})

test('queued progress and cancellation save localized content without changing the queue operation', async () => {
  const f = fixture()
  f.state.queued = true
  const pending = f.run('zh-CN')
  await Bun.sleep(0)
  expect(f.progress.message?.content).toBe('排队中 · 第 2 位')
  f.progress.cancel?.()
  await pending
  await Bun.sleep(0)
  expect(f.writes[1].payload).toMatchObject({ settled: false, receipt: { id, content: '排队中 · 第 2 位' } })
  expect(f.writes[2].operation).toEqual({ type: 'cancelQueuedLanding', id })
  expect(f.writes[3].payload).toMatchObject({ settled: true, receipt: { id, content: '已取消合入' } })
  expect(f.progress.message?.content).toBe('已取消合入')
})

test('reopening a queued task in another language resumes the original job', async () => {
  const f = await reopened()
  const stop = resumeLandingProgress(f.owner, f.task, 'east', f.storage, () => true, undefined, 'ja')
  try {
    await Bun.sleep(0)
    expect(f.progress.message?.content).toBe('待機中 · #2')
    f.progress.cancel?.()
    await Bun.sleep(0)
    expect(f.progress.message?.content).toBe('取り込みをキャンセルしました')
    expect(f.writes.map(row => row.operation?.type ?? row.payload.type)).toEqual([
      'saveLandingReceipt', 'cancelQueuedLanding', 'saveLandingReceipt',
    ])
  } finally {
    stop?.()
  }
})
