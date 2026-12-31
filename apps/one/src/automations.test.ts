import { expect, test } from 'bun:test'
import type { Automation, AutomationRun, AutomationsState, WakuClient, WakuConnectionState } from '@waku/client'
import {
  automationInput, automationPreference, automationsPreferenceKey, nextAutomationRun, saveAutomation,
  automationDetail, detailOwner, automationRunRows, changeAutomation, scheduleRows, watchAutomations, type AutomationHost,
} from './automations'

function schedule(name: string): Automation {
  return {
    id: 'same', name, prompt: 'Check dependencies', provider: 'codex', model: 'chosen',
    projectPath: '/Examples/One', workspace: 'worktree', baseBranch: 'dev', sessionId: null,
    schedule: { kind: 'weekly', dayOfWeek: 2, hour: 9, minute: 30 },
    webhookSecret: null, timezone: 'UTC', enabled: true, precheck: null, missedRunGraceMinutes: 10,
    reuseSession: true, lastSessionId: 'previous', nextRunAt: 20, lastRunAt: 10,
    lastRunStatus: 'completed', lastRefusalKey: null, createdAt: 1, updatedAt: 2,
  }
}

function run(scheduledFor: number, automationId = 'same'): AutomationRun {
  return {
    id: 'run', automationId, trigger: 'scheduled', status: 'failed', scheduledFor,
    startedAt: null, finishedAt: null, sessionId: null, messageId: null, turnId: null,
    error: 'Missing checkout', precheck: null, refusalKey: null, refusalCount: 1,
    createdAt: scheduledFor, updatedAt: scheduledFor,
  }
}

function host(key: string, name: string, runs: AutomationRun[] = []) {
  const requests: unknown[] = []
  const client = {
    connected: true,
    async request(command: unknown) {
      requests.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  return { key, identity: {}, connection: {}, client, requests, state: { automations: [schedule(name)], runs } }
}

test('schedules and run history search different fields and resolve names on the originating daemon', () => {
  const remote = host('remote', 'alpha', [run(1), run(3, 'deleted')])
  const local = host('local', 'Zulu', [run(2)])
  const hosts = [local, remote]
  expect(scheduleRows(hosts, '  DEPENDENCIES ').map(row => row.host.key)).toEqual(['remote', 'local'])
  expect(scheduleRows(hosts, '/examples/one')).toHaveLength(2)
  expect(scheduleRows(hosts, 'missing')).toHaveLength(0)
  expect(automationRunRows(hosts, 'CHECKOUT', 'ja').map(row => [row.host.key, row.name])).toEqual([
    ['remote', '削除されたオートメーション'], ['local', 'Zulu'], ['remote', 'alpha'],
  ])
  expect(automationRunRows(hosts, ' zULU ', 'en').map(row => row.run.scheduledFor)).toEqual([2])
  expect(automationRunRows(hosts, 'dependencies', 'en')).toHaveLength(0)
  expect(remote.state.runs.map(row => row.scheduledFor)).toEqual([1, 3])
})

test('pausing preserves editor fields and only sends the webhook switch to the originating host', async () => {
  const local = host('local', 'Shared')
  const remote = host('remote', 'Shared')
  remote.state.automations[0]!.webhookSecret = 'fixture'
  const hosts = [remote, local]
  const rows = scheduleRows(hosts, '')
  expect(rows.map(row => row.host.key)).toEqual(['local', 'remote'])
  await changeAutomation(rows[1]!, 'pause', key => hosts.find(h => h.key === key), 'en')
  expect(local.requests).toEqual([])
  expect(remote.requests).toEqual([{
    type: 'upsertAutomation',
    input: {
      id: 'same', name: 'Shared', prompt: 'Check dependencies', provider: 'codex', model: 'chosen',
      projectPath: '/Examples/One', workspace: 'worktree', baseBranch: 'dev', sessionId: null,
      schedule: { kind: 'weekly', dayOfWeek: 2, hour: 9, minute: 30 },
      webhook: true, timezone: 'UTC', enabled: false, precheck: null, missedRunGraceMinutes: 10,
      reuseSession: true,
    },
  }])
})

test('old rows cannot run, remove or overwrite a replacement after a reconnect or broadcast', async () => {
  const old = host('east', 'Original')
  const row = scheduleRows([old], '')[0]!
  const replacement = host('east', 'Replacement')
  await expect(changeAutomation(row, 'run', () => replacement, 'en')).rejects.toThrow()
  await expect(changeAutomation(row, 'remove', () => undefined, 'en')).rejects.toThrow()
  const updated: AutomationHost = { ...old, state: replacement.state }
  await expect(changeAutomation(row, 'resume', () => updated, 'en')).rejects.toThrow()
  expect(replacement.requests).toEqual([])
  expect(old.requests).toEqual([])
  await changeAutomation(row, 'run', () => old, 'en')
  expect(old.requests).toEqual([{ type: 'runAutomationNow', automationId: 'same' }])
})

test('a newer document wins over a late seed, failed read, disconnect or unmount', async () => {
  let broadcast!: (state: AutomationsState) => void
  let connection!: (value: WakuConnectionState) => void
  let stopped = 0
  const reads: ReturnType<typeof Promise.withResolvers<unknown>>[] = []
  const client = {
    connected: true,
    subscribeAutomations(listener: typeof broadcast) {
      broadcast = listener
      return () => stopped++
    },
    subscribeConnectionState(listener: typeof connection) {
      connection = listener
      listener('connected')
      return () => stopped++
    },
    request() {
      const read = Promise.withResolvers<unknown>()
      reads.push(read)
      return read.promise
    },
  } as unknown as WakuClient
  const events: (AutomationsState | null | 'error')[] = []
  const stop = watchAutomations({ key: 'local', identity: {}, client }, doc => events.push(doc?.state ?? null), () => events.push('error'))
  const fresh = { automations: [schedule('Fresh')], runs: [] }
  const stale = { type: 'automations', state: { automations: [], runs: [] } }
  broadcast(fresh)
  reads[0]!.resolve(stale)
  await Promise.resolve()
  expect(events).toEqual([null, fresh])
  connection('disconnected')
  connection('connected')
  connection('disconnected')
  connection('connected')
  reads[1]!.reject(new Error('stale'))
  reads[2]!.resolve(stale)
  await Promise.resolve()
  expect(events.slice(2)).toEqual([null, null, null, null, stale.state])
  connection('connected')
  reads[3]!.reject(new Error('offline'))
  await Promise.resolve()
  expect(events.at(-1)).toBe('error')
  connection('connected')
  stop()
  reads[4]!.resolve(stale)
  await Promise.resolve()
  expect(events.at(-1)).toBeNull()
  expect(stopped).toBe(2)
})

test('the Automations switch inherits desktop settings until explicitly changed for that owner', () => {
  expect(automationsPreferenceKey('a')).not.toBe(automationsPreferenceKey('b'))
  expect(automationPreference(null, true)).toBeTrue()
  expect(automationPreference(null, false)).toBeFalse()
  expect(automationPreference('0', true)).toBeFalse()
  expect(automationPreference('1', false)).toBeTrue()
})

test('paused schedules hide computed occurrences and countdowns use daemon seconds', () => {
  const a = schedule('Pause')
  const now = 20000
  for (const [seconds, label] of [[-1, 'in under a minute'], [60, 'in 1m'], [7201, 'in 2h'], [86400, 'in 1d']] as const) {
    a.nextRunAt = now / 1000 + seconds
    expect(nextAutomationRun(a, now, 'en')).toBe(label)
  }
  expect(nextAutomationRun({ ...a, enabled: false }, now, 'en')).toBe('—')
})

test('an open editor rejects changed definitions, deleted rows and switched clients before writing', async () => {
  const owner = host('east', 'Original')
  const original = owner.state.automations[0]!
  const input = { ...automationInput(original), name: 'Replacement' }
  const other = host('east', 'Original')
  const save = (live?: AutomationHost) => saveAutomation(owner, original, input, live, 'en')
  await expect(save(other)).rejects.toThrow()
  await expect(save()).rejects.toThrow()
  await expect(save({ ...owner, state: { automations: [], runs: [] } })).rejects.toThrow()
  await expect(save({ ...owner, state: { automations: [schedule('Changed')], runs: [] } })).rejects.toThrow()
  await expect(saveAutomation(owner, original, { ...input, id: null }, owner, 'en')).rejects.toThrow()
  expect(owner.requests).toEqual([])
  expect(other.requests).toEqual([])
  owner.client.request = async command => {
    owner.requests.push(command)
    return { type: 'automation', automation: { ...original, name: 'Replacement' } }
  }
  await save({ ...owner, state: { automations: [{ ...original, lastRunAt: 25 }], runs: [run(25)] } })
  expect(owner.requests).toEqual([{ type: 'upsertAutomation', input }])
})

test('automation details follow the configured host through reconnect but never follow a reused host ID', async () => {
  const first = host('remote:east', 'Report', [run(10)])
  const selected = automationDetail(first, 'same')
  const local = host('local', 'Local', [run(20)])
  const replaced = host('remote:east', 'Other machine', [run(30)])
  expect(detailOwner([local], selected)).toBeUndefined()
  expect(detailOwner([local, replaced], selected)).toBeUndefined()
  const next = { ...host('remote:east', 'Reconnected', [run(40)]), identity: first.identity }
  expect(detailOwner([local, next], selected)).toBe(next)
  const row = scheduleRows([first], '')[0]!
  for (const action of ['remove', 'pause', 'run'] as const)
    await expect(changeAutomation(row, action, () => next, 'en')).rejects.toThrow()
  expect(first.requests).toEqual([])
  expect(next.requests).toEqual([])
  expect(local.requests).toEqual([])
})

test('a reused client gets a new write boundary after reconnect, even with unchanged definitions', async () => {
  const source = host('east', 'Same schedule')
  const listeners = new Set<(phase: WakuConnectionState) => void>()
  source.client.subscribeConnectionState = listener => {
    listeners.add(listener)
    listener('connected')
    return () => listeners.delete(listener)
  }
  source.client.subscribeAutomations = () => () => {}
  source.client.request = async command => {
    source.requests.push(command)
    return { type: 'automations', state: source.state }
  }
  const documents: AutomationHost[] = []
  const stop = watchAutomations(source, doc => { if (doc) documents.push(doc) }, () => {})
  await Promise.resolve()
  for (const listener of listeners) {
    listener('disconnected')
    listener('connected')
  }
  await Promise.resolve()
  stop()
  const [before, after] = documents
  expect(before!.connection).not.toBe(after!.connection)
  expect(detailOwner([after!], automationDetail(before!, 'same'))).toBe(after!)
  const automation = source.state.automations[0]!
  await expect(saveAutomation(before!, automation, automationInput(automation), after, 'en')).rejects.toThrow()
  await expect(changeAutomation({ host: before!, automation }, 'remove', () => after, 'en')).rejects.toThrow()
  expect(source.requests).toEqual([{ type: 'getAutomations' }, { type: 'getAutomations' }])
})
