import { expect, test } from 'bun:test'
import type { AgentSession, SlashCommand, WakuClient } from '@waku/client'
import { compactContext, consumeCompact, type CompactTarget } from './compact-context'

function fixture() {
  const task = {
    id: 'task',
    provider: 'codex',
    project_id: 'p',
    status: 'idle',
    messages: [{ role: 'user' }],
    turns: [],
    workspace: { kind: 'worktree', path: '/wt' },
    provider_cursor: { session_id: 'existing' },
  } as unknown as AgentSession
  const state = {
    active: true,
    unchanged: true,
    cleared: 0,
    live: task,
    runtime: 'runtime' as string | null,
    commands: [] as Partial<SlashCommand>[],
  }
  const calls: any[] = []
  const notices: string[] = []
  const client = {
    connected: true,
    async request(payload: any, id?: string, runtime?: string) {
      calls.push({ payload, id, runtime })
      switch (payload.type) {
        case 'getSettings':
          return { type: 'settings', settings: {} }
        case 'workspace':
          expect(payload.operation.type).toBe('discoverSlashCommands')
          return { type: 'workspace', result: { type: 'slashCommands', commands: state.commands } }
        case 'loadTaskState':
          return { type: 'taskState', sessions: [state.live], projects: [] }
        case 'hydrateSession':
          return { type: 'session', session: state.live }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: state.runtime }
        case 'probeProvider':
          return { type: 'providerProbe', probe: { installed: true, path: '/bin/provider' } }
        case 'start':
          return { type: 'started' }
        case 'compact':
          return { type: 'ack' }
        default:
          throw new Error(payload.type)
      }
    },
  } as unknown as WakuClient
  const target: CompactTarget = {
    client,
    task,
    cwd: '/wt',
    draft: false,
    current: () => state.active,
    notify: (text) => notices.push(text),
    observe: async () => {
      calls.push({ payload: { type: 'observe' } })
    },
  }
  const submit = (text = '  /compact\n') =>
    consumeCompact(
      text,
      target,
      () => state.unchanged,
      () => state.cleared++,
    )
  return { target, state, notices, calls, submit }
}

test('reserved compaction attaches and observes before control delivery without a message or checkpoint', async () => {
  const f = fixture()
  expect(await f.submit()).toBe(true)
  expect(f.state.cleared).toBe(1)
  expect(f.calls.map((call) => call.payload.type)).toEqual([
    'hydrateSession',
    'attachSession',
    'observe',
    'loadTaskState',
    'compact',
  ])
  expect(f.calls.at(-1)).toEqual({ payload: { type: 'compact' }, id: 'task', runtime: 'runtime' })
})

test('project commands, templates and arguments remain on the ordinary submission path', async () => {
  const f = fixture()
  f.target.task.provider = 'claude'
  expect(await f.submit('/compact notes')).toBe(false)
  expect(f.calls).toHaveLength(0)
  for (const scope of ['Project', 'User', 'Skill', 'Builtin'] as const) {
    f.state.commands = [{ scope, name: 'compact', template: scope === 'Builtin' ? 'custom' : null }]
    expect(await f.submit()).toBe(false)
  }
  f.state.commands = []
  expect(await f.submit()).toBe(false)
  expect(f.state.cleared).toBe(0)
  f.state.commands = [{ name: 'compact', scope: 'Builtin', template: null }]
  expect(await f.submit()).toBe(true)
  expect(f.calls.at(-1).payload.type).toBe('compact')
})

test('an idle provider starts with its existing conversation and the selected checkout', async () => {
  const f = fixture()
  f.state.runtime = null
  await compactContext(f.target)
  const started = f.calls.find((call) => call.payload.type === 'start')
  expect(started.payload.options).toMatchObject({
    cwd: '/wt',
    providerCursor: f.target.task.provider_cursor,
  })
  expect(f.calls.at(-1).runtime).toBe(started.runtime)
  expect(f.calls.at(-1).id).toBe('task')
})

test('busy tasks and unsent drafts report a notice without queuing compaction', async () => {
  const f = fixture()
  f.target.draft = true
  await f.submit()
  f.target.draft = false
  f.state.live = { ...f.target.task, status: 'working' }
  await f.submit()
  expect(f.notices).toEqual([
    'Nothing to compact yet — send a message first',
    'Wait for the current turn to finish before compacting',
  ])
  expect(f.calls.map((call) => call.payload.type)).toEqual(['hydrateSession'])
})

test('a changed draft or a stale host visit cannot dispatch compaction', async () => {
  const f = fixture()
  f.state.unchanged = false
  expect(await f.submit()).toBe(true)
  expect(f.state.cleared).toBe(0)
  f.target.observe = async () => {
    f.state.active = false
  }
  await expect(compactContext(f.target)).rejects.toThrow('selected task changed')
  expect(f.calls.some((call) => call.payload.type === 'compact')).toBe(false)
})

test('a new turn during runtime attachment prevents compaction and duplicate dispatch', async () => {
  const f = fixture()
  f.target.observe = async () => {
    f.state.live = { ...f.target.task, status: 'working' }
  }
  await Promise.all([compactContext(f.target), compactContext(f.target)])
  expect(f.calls.filter((c) => c.payload.type === 'attachSession')).toHaveLength(1)
  expect(f.calls.some((c) => c.payload.type === 'compact')).toBe(false)
  expect(f.notices).toEqual(['Wait for the current turn to finish before compacting'])
})
