import { landingMessage } from './landing-message'
import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { landingAcknowledgementKey, landingReceipts, type LandingCatalog } from './landing-receipt'

const id = '00000000-1111-2222-3333-444444444444'
const owner = {
  daemon: 'east',
  taskId: 'task',
  cwd: '/branch',
  historyGeneration: 4,
  incognito: false,
}
const landed = { base: 'dev', commits: [], ahead: 1 }

test('remote landing conflict acknowledgements are scoped to the transport', () => {
  const legacy = 'goddard.one.landing-ack:' + JSON.stringify(['east', '/branch', id])
  expect(landingAcknowledgementKey('east', '/branch', id)).toBe(legacy)
  expect(landingAcknowledgementKey('east', '/branch', id, 'transport-a')).not.toBe(legacy)
  expect(landingAcknowledgementKey('east', '/branch', id, 'transport-a')).not.toBe(
    landingAcknowledgementKey('east', '/branch', id, 'transport-b'),
  )
})
function fixture() {
  const data = new Map<string, string>()
  const storage = {
    get length() {
      return data.size
    },
    key: (i: number) => [...data.keys()][i] ?? null,
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => data.set(key, value),
    removeItem: (key: string) => data.delete(key),
  } as Storage
  const state = {
    active: true,
    catalog: { projects: [], sessions: [] } as LandingCatalog,
    rejectTask: '',
    root: owner.cwd,
    ack: true,
    job: {
      id,
      kind: 'land',
      taskId: 'task',
      cwd: '/branch',
      state: 'finished',
      result: { type: 'land', outcome: { landed } },
    } as any,
  }
  const calls: string[] = []
  const written: { task: string; id: string; generation: number }[] = []
  const client = {
    connected: true,
    landingReceiptsAvailable: true,
    async request(command: any, task?: string) {
      calls.push(command.operation?.type ?? command.type)
      if (command.operation?.type === 'inspectBranchMetadata')
        return {
          type: 'workspace',
          result: { type: 'branchMetadata', snapshot: { repository: state.root } },
        }
      if (command.type === 'workspace') {
        expect(command.operation).toEqual({ type: 'landingJob', id })
        return { type: 'workspace', result: { type: 'landingJob', job: state.job } }
      }
      if (command.type === 'loadTaskState') return { type: 'taskState', ...state.catalog }
      written.push({ task: task!, id: command.receipt.id, generation: command.historyGeneration })
      if (task !== owner.taskId) {
        expect(command).toMatchObject({
          type: 'saveLandingReceipt',
          settled: false,
          receipt: { role: 'system', notice: { type: 'landed', ...landed } },
        })
        return { type: state.rejectTask === task ? 'error' : 'ack' }
      }
      expect(task).toBe('task')
      expect(command).toMatchObject({
        type: 'saveLandingReceipt',
        historyGeneration: 4,
        settled: false,
        receipt: { id, role: 'system', notice: { type: 'landed', base: 'dev' } },
      })
      return { type: state.ack ? 'ack' : 'error' }
    },
  } as unknown as WakuClient
  const recover = (options = owner) =>
    landingReceipts(options, storage).recover(client, () => state.active)
  return { data, storage, state, calls, client, recover, written }
}
test('a fresh panel recovers only its own completed landing without starting a new job', async () => {
  const f = fixture()
  landingReceipts(owner, f.storage).remember(id)
  expect([...f.data.values()]).toEqual([JSON.stringify({ [id]: 4 })])
  for (const other of [
    { daemon: 'west' },
    { cwd: '/other' },
    { taskId: 'other' },
    { incognito: true },
  ])
    expect(await f.recover({ ...owner, ...other })).toBe(false)
  expect(f.calls).toEqual([])
  expect(await f.recover()).toBe(true)
  expect(await f.recover()).toBe(false)
  expect(f.calls).toEqual(['landingJob', 'saveLandingReceipt'])
  expect(f.data.size).toBe(0)
})
test('incognito and rewritten task histories cannot replay a landing receipt', async () => {
  const f = fixture()
  landingReceipts({ ...owner, incognito: true }, f.storage).remember(id)
  expect(f.data.size).toBe(0)
  landingReceipts(owner, f.storage).remember(id)
  await f.recover({ ...owner, historyGeneration: 5 })
  expect(f.data.size).toBe(0)
  expect(f.calls).toEqual([])
})
test('pending and unacknowledged receipts remain recoverable and concurrent reads share one write', async () => {
  const f = fixture()
  landingReceipts(owner, f.storage).remember(id)
  f.state.job.state = 'running'
  await f.recover()
  expect(f.data.size).toBe(1)
  f.state.job.state = 'finished'
  f.state.ack = false
  await expect(f.recover()).rejects.toThrow('acknowledge')
  expect(f.data.size).toBe(1)
  f.state.ack = true
  await Promise.all([f.recover(), f.recover()])
  expect(f.calls.filter((c) => c === 'saveLandingReceipt')).toHaveLength(2)
  expect(f.data.size).toBe(0)
})
test('expired, canceled, mismatched and conflicted jobs never write a landed notice', async () => {
  for (const change of [
    null,
    { state: 'canceled' },
    { id: 'other' },
    { taskId: 'other' },
    { kind: 'submit' },
    { cwd: '/other' },
    { result: { type: 'land', outcome: { conflict: {} } } },
  ]) {
    const f = fixture()
    landingReceipts(owner, f.storage).remember(id)
    f.state.job = change ? { ...f.state.job, ...change } : null
    expect(await f.recover()).toBe(false)
    expect(f.calls).toEqual(change?.cwd ? ['landingJob', 'inspectBranchMetadata'] : ['landingJob'])
  }
})

test('a late receipt acknowledgement preserves newer jobs in the same checkout', async () => {
  const f = fixture()
  const journal = landingReceipts(owner, f.storage)
  journal.remember(id)
  const writing = journal.save(f.client, id, landed)
  const next = '00000000-1111-2222-3333-555555555555'
  landingReceipts(owner, f.storage).remember(next)
  await writing
  expect([...f.data.values()]).toEqual([JSON.stringify({ [next]: 4 })])
})

test('leaving a checkout during recovery keeps the result pending', async () => {
  const f = fixture()
  landingReceipts(owner, f.storage).remember(id)
  const checking = f.recover()
  f.state.active = false
  expect(await checking).toBe(false)
  expect(f.calls).toEqual(['landingJob'])
  expect(f.data.size).toBe(1)
})

test('landing receipt recovery confirms checkout aliases with the owning daemon', async () => {
  const f = fixture()
  landingReceipts(owner, f.storage).remember(id)
  f.state.job.cwd = f.state.root = '/canonical/branch'
  expect(await f.recover()).toBe(true)
  expect(f.calls).toEqual(['landingJob', 'inspectBranchMetadata', 'saveLandingReceipt'])
})

const sibling = {
  id: 'sibling',
  project_id: 'parent',
  workspace: { kind: 'worktree', path: owner.cwd, name: 'branch' },
  history_generation: 8,
} as const

test('a landed notice reaches only tasks sharing the exact checkout at submission and completion', async () => {
  const f = fixture()
  const catalog: LandingCatalog = {
    projects: [
      { id: 'parent', path: '/repo' },
      { id: 'direct', path: owner.cwd },
    ],
    sessions: [
      { ...sibling, id: owner.taskId },
      sibling,
      { ...sibling, id: 'private', incognito: true },
      { ...sibling, id: 'adopted', workspace: { ...sibling.workspace, adoptedBy: 'sibling' } },
      { ...sibling, id: 'other', workspace: { ...sibling.workspace, path: '/branch-two' } },
      { ...sibling, id: 'local', workspace: { kind: 'local' } },
      { ...sibling, id: 'project', project_id: 'direct', workspace: { kind: 'local' } },
      { ...sibling, id: 'rewound' },
      { ...sibling, id: 'moved' },
    ],
  }
  const journal = landingReceipts(owner, f.storage)
  journal.remember(id, catalog)
  const record = [...f.data.values()][0]!
  expect(record).not.toContain('private')
  expect(record).not.toContain(owner.cwd)
  expect(record).not.toContain('adopted')
  f.state.catalog = {
    ...catalog,
    sessions: [
      ...catalog.sessions.slice(0, -2),
      { ...sibling, id: 'rewound', history_generation: 9 },
      { ...sibling, id: 'moved', workspace: { kind: 'local' } },
      { ...sibling, id: 'new' },
    ],
  }
  await journal.save(f.client, id, landed)
  expect(f.written.map((row) => [row.task, row.generation])).toEqual([
    ['task', 4],
    ['sibling', 8],
    ['project', 8],
  ])
  expect(new Set(f.written.map((row) => row.id)).size).toBe(3)
  expect(f.data.size).toBe(0)
})

test('a lost linked acknowledgement replays the original message ids after reopening', async () => {
  const f = fixture()
  f.state.catalog = { projects: [], sessions: [sibling] }
  const journal = landingReceipts(owner, f.storage)
  journal.remember(id, f.state.catalog)
  f.state.rejectTask = sibling.id
  await expect(journal.save(f.client, id, landed)).rejects.toThrow('acknowledge')
  expect(f.data.size).toBe(1)
  f.state.rejectTask = ''
  expect(await f.recover()).toBeTrue()
  expect(f.written).toHaveLength(4)
  expect(f.written.slice(2)).toEqual(f.written.slice(0, 2))
  expect(await f.recover()).toBeFalse()
  expect(f.data.size).toBe(0)
})

test('a private source never journals or broadcasts its landing to linked tasks', async () => {
  const f = fixture()
  const journal = landingReceipts({ ...owner, incognito: true }, f.storage)
  journal.remember(id, { projects: [], sessions: [sibling] })
  await journal.save(f.client, id, landed)
  expect(f.written.map((row) => row.task)).toEqual(['task'])
  expect(f.data.size).toBe(0)
})

test('a fast result waits for the initial progress write and settles its exact row', async () => {
  const f = fixture()
  const journal = landingReceipts(owner, f.storage)
  journal.remember(id)
  const calls: { id: string; settled: boolean; content: string }[] = []
  let acknowledge!: () => void
  const pending = new Promise<void>((resolve) => {
    acknowledge = resolve
  })
  const client = {
    connected: true,
    async request(command: any) {
      calls.push({
        id: command.receipt.id,
        settled: command.settled,
        content: command.receipt.content,
      })
      if (!command.settled) await pending
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const opening = journal.startProgress(client, landingMessage(id, 'Landing…'))
  const saving = journal.save(client, id, landed)
  await Promise.resolve()
  expect(calls).toHaveLength(1)
  acknowledge()
  await Promise.all([opening, saving])
  expect(calls).toEqual([
    { id, settled: false, content: 'Landing…' },
    { id, settled: true, content: 'Landed on dev' },
  ])
  expect(f.data.size).toBe(0)
})

test('an expired job settles its saved progress while an uncertain initial write also tries insertion', async () => {
  for (const acknowledged of [true, false]) {
    const f = fixture()
    const journal = landingReceipts(owner, f.storage)
    journal.remember(id)
    const writes: boolean[] = []
    const client = {
      connected: true,
      landingReceiptsAvailable: true,
      async request(command: any) {
        if (command.type === 'workspace')
          return { type: 'workspace', result: { type: 'landingJob', job: null } }
        writes.push(command.settled)
        if (writes.length === 1 && !acknowledged) throw new Error('offline')
        return { type: 'ack' }
      },
    } as unknown as WakuClient
    await journal.startProgress(client, landingMessage(id, 'Landing…'))
    const outcomes: string[] = []
    await landingReceipts(owner, f.storage, acknowledged ? 'en' : 'ja').recover(
      client,
      () => true,
      (message) => outcomes.push(message.content),
    )
    expect(outcomes[0]).toContain(acknowledged ? 'expired' : '有効期限')
    expect(writes).toEqual(acknowledged ? [false, true] : [false, false, true])
    expect(f.data.size).toBe(0)
  }
})
