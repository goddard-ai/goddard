import { stopOwnedTask } from './stop-recovering-task'
import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  createBackgroundWork,
  canStop,
  renderWorkOutput,
  elapsedWork,
  type WorkItem,
} from './background-work'
import { backgroundTab, expandBackgroundTab, openPanelTab } from './panel-tabs'

function item(providerId: string, overrides: Partial<WorkItem> = {}): WorkItem {
  return {
    key: { kind: 'process', providerId },
    title: 'run ' + providerId,
    startedAtMs: 100,
    updatedAtMs: 100,
    background: true,
    canStop: true,
    controlId: 'control',
    status: 'running',
    outputTruncated: false,
    ...overrides,
  }
}
function fixture() {
  const calls: unknown[][] = []
  const client = {
    connected: true,
    async notify(...args: unknown[]) {
      calls.push(args)
    },
    async request(...args: unknown[]) {
      calls.push(args)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const work = createBackgroundWork(client, 'task', 'runtime')
  const up = (row: WorkItem) => work.receive({ type: 'upsert', ...row })
  return { work, up, calls }
}

test('process reconciliation leaves agents live, keeps detached history and caps exited processes', () => {
  const { work, up } = fixture()
  const agent = item('bot', { key: { kind: 'subagent', providerId: 'same' } })
  up(agent)
  up(item('same'))
  up(item('short', { background: false }))
  work.receive({ type: 'reconcileProcesses', items: [{}] })
  expect(work.getSnapshot().every((row) => row.status === 'running')).toBe(true)
  work.receive({ type: 'reconcileProcesses', items: [] })
  work.settle('completed')
  expect(work.getSnapshot().map((row) => row.status)).toEqual(['running', 'lost'])
  work.receive({ type: 'reconcileLive', items: [] })
  expect(work.getSnapshot()[0]?.status).toBe('lost')
  for (let i = 0; i < 10; i++) up(item('job' + i, { status: 'completed' }))
  expect(work.getSnapshot().map((row) => row.key.providerId)).toEqual([
    'same',
    'job9',
    'job8',
    'job7',
    'job6',
    'job5',
  ])
  for (let i = 0; i < 26; i++)
    up(item('bot', { key: { kind: 'subagent', providerId: String(i) }, status: 'failed' }))
  expect(work.getSnapshot()).toHaveLength(24)
})

test('stop uses the exact runtime and control ID, stays pending across refresh and cannot leak to a replacement', async () => {
  const { work, up, calls } = fixture()
  const row = item('abc')
  up(row)
  work.refresh()
  await work.stop(row)
  up({ ...row, title: '', controlId: null })
  expect(work.getSnapshot()[0]).toMatchObject({
    title: row.title,
    status: 'stopping',
    controlId: 'control',
  })
  expect(canStop(work.getSnapshot()[0]!)).toBe(false)
  await work.stop(row)
  expect(calls).toEqual([
    [{ type: 'refreshBackgroundWork' }, 'task', 'runtime'],
    [
      { type: 'stopBackgroundWork', key: row.key, controlId: 'control' },
      'task',
      'runtime',
      { timeoutMs: 15000 },
    ],
  ])
  work.receive({ type: 'stopFailed', key: row.key, message: 'denied' })
  expect(work.getSnapshot()[0]).toMatchObject({ status: 'running', detail: 'denied' })
  up({ ...row, controlId: 'another' })
  await work.stop(row)
  work.retire()
  await work.stop({ ...row, controlId: 'another' })
  work.refresh()
  expect(calls).toHaveLength(2)
  expect(work.getSnapshot()[0]?.status).toBe('lost')
})

test('a cancelled turn retains a stopping foreground process until provider exit or grace expiry', () => {
  const { work, up } = fixture()
  up(item('short', { background: false, status: 'stopping' }))
  work.settle('stopped')
  expect(work.getSnapshot()).toHaveLength(1)
  work.refresh()
  expect(work.getSnapshot()).toHaveLength(0)
})

test('output deltas preserve complete UTF-8 characters, progress redraws and provider timing', () => {
  const { work, up } = fixture()
  const row = item('build', { output: '漢' + 'x'.repeat(512 * 1024 - 3) })
  up(row)
  work.receive({ type: 'outputDelta', key: row.key, delta: '!' })
  up({ ...row, output: null, status: 'completed', durationMs: 61230 })
  const done = work.getSnapshot()[0]!
  expect(done.outputTruncated).toBe(true)
  expect(done.output === 'x'.repeat(512 * 1024 - 3) + '!').toBe(true)
  expect(elapsedWork(done, 5000000)).toBe('1m 01s')
  expect(renderWorkOutput('abcd\r界\x1b[K\nstart\r\x1b[2K\x1b[32mok\x1b[0m')).toBe('界\nok')
  expect(renderWorkOutput('abc\rZ')).toBe('Zbc')
})

test('accordion retargets a tab in place or activates the existing tab, scoped by task and runtime', () => {
  const first = backgroundTab('task:t', 'r', item('first'))
  const second = backgroundTab('task:t', 'r', item('second'))
  expect(first.id).not.toBe(backgroundTab('task:t', 'other', item('first')).id)
  const initial = openPanelTab({ tabs: [], selected: {} }, first)
  expect(expandBackgroundTab(initial, first, item('second')).tabs).toEqual([second])
  const both = openPanelTab(initial, second)
  const changed = expandBackgroundTab(both, second, item('first'))
  expect(changed.selected['task:t']).toBe(first.id)
  expect(changed.tabs).toEqual([first, second])
})

test('streaming output updates the panel without invalidating the header', async () => {
  const { work, up } = fixture()
  const row = item('build')
  up(row)
  const summary = work.getSummary()
  const updated = Promise.withResolvers<void>()
  const unsubscribe = work.subscribe(() => updated.resolve())
  work.receive({ type: 'outputDelta', key: row.key, delta: 'line' })
  await updated.promise
  unsubscribe()
  expect(work.getSummary()).toBe(summary)
  expect(work.getSnapshot()[0]?.output).toBe('line')
})

test('turn Stop dispatches foreground stops before both cancellations and skips detached or stopping work', async () => {
  const calls: string[] = []
  const pending = Promise.withResolvers<{ type: 'ack' }>()
  const client = {
    connected: true,
    async request(
      command: { type: string; controlId?: string },
      taskId: string,
      runtimeId?: string,
    ) {
      calls.push([command.type, taskId, runtimeId, command.controlId].join('/'))
      if (command.type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'runtime' }
      if (command.type === 'stopBackgroundWork') return pending.promise
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const registry = createBackgroundWork(client, 'task', 'runtime')
  for (const row of [
    item('shell', { background: false, controlId: 'shell' }),
    item('agent', {
      background: false,
      key: { kind: 'subagent', providerId: 'child' },
      controlId: 'child',
    }),
    item('detached'),
    item('stopping', { background: false, status: 'stopping' }),
    item('observer', { background: false, canStop: false }),
  ])
    registry.receive({ type: 'upsert', ...row })
  try {
    await stopOwnedTask(client, 'task', () => true, registry)
    expect(calls).toEqual([
      'attachSession/task//',
      'stopBackgroundWork/task/runtime/shell',
      'stopBackgroundWork/task/runtime/child',
      'cancel/task/runtime/',
      'cancelComputerUse/task/runtime/',
    ])
    expect(registry.getSnapshot().find((row) => row.key.providerId === 'detached')?.status).toBe(
      'running',
    )
  } finally {
    pending.resolve({ type: 'ack' })
  }
})

test('a stale Stop cannot cancel a replacement runtime or use controls from another client', async () => {
  const calls: string[] = []
  const client = {
    connected: true,
    async request(command: { type: string }) {
      calls.push(command.type)
      return { type: 'sessionRuntime', runtimeId: 'replacement' }
    },
  } as unknown as WakuClient
  const old = createBackgroundWork(client, 'task', 'original')
  const wrongClient = createBackgroundWork({ ...client } as WakuClient, 'task', 'replacement')
  const retired = createBackgroundWork(client, 'task', 'replacement')
  retired.retire()
  for (const registry of [old, wrongClient, retired])
    await expect(stopOwnedTask(client, 'task', () => true, registry)).rejects.toThrow(
      'runtime changed',
    )
  expect(calls).toEqual(['attachSession', 'attachSession', 'attachSession'])
})

test('activity links use the provider origin and survive partial refreshes and process exit', () => {
  const { work, up } = fixture()
  const row = item('job', { originActivityId: 'source', command: 'build' })
  up(row)
  expect(work.forActivity('job')).toBeUndefined()
  expect(work.forActivity('source')?.status).toBe('running')
  up(item('job', { originActivityId: null, status: 'completed' }))
  expect(work.forActivity('source')).toMatchObject({ command: 'build', status: 'completed' })
  up(item('job', { originActivityId: 'replacement' }))
  expect(work.forActivity('source')).toBeUndefined()
  expect(work.forActivity('replacement')?.title).toBe('run job')
})

test('command activity supplies foreground work only for providers without native command tracking', () => {
  const { work, up } = fixture()
  const activity = {
    id: 'row',
    source_id: 'source',
    kind: 'command',
    title: 'Build',
    display_target: 'build',
    complete: false,
    failed: false,
    detail: null,
    output: 'progress',
  } as import('@waku/client').ActivityItem
  work.observeCommand('codex', activity)
  work.observeCommand('claude', activity)
  work.observeCommand('amp', { ...activity, kind: 'tool' })
  expect(work.getSnapshot()).toHaveLength(0)
  work.observeCommand('amp', activity)
  expect(work.forActivity('source')).toMatchObject({
    command: 'build',
    status: 'running',
    canStop: false,
    output: 'progress',
  })
  work.observeCommand('amp', { ...activity, complete: true })
  expect(work.forActivity('source')).toBeUndefined()
  work.observeCommand('amp', { ...activity, source_id: null })
  expect(work.getSnapshot()[0]?.key.providerId).toBe('row')
  work.settle('completed')
  expect(work.getSnapshot()).toHaveLength(0)
  up(item('source', { originActivityId: 'source' }))
  work.observeCommand('amp', { ...activity, complete: true })
  expect(work.forActivity('source')?.background).toBe(true)
})
