import { environmentOptions } from './execution-environment'
import { expect, test } from 'bun:test'
import type { AgentSession, WakuClient } from '@waku/client'
import type { CompactTarget } from './compact-context'
import {
  accessMenu,
  accessOptions,
  accessPreferences,
  changeAccess,
  importAccessDefaults,
} from './access-mode'
import { newTask } from './new-task'
import { effortKeys, openChoices } from './workspace-keyboard'
import { withWorkspaceUse } from './workspace-use'

test('Command-period advances access modes in desktop order and wraps', () => {
  const event = {
    key: '.',
    metaKey: true,
    altKey: false,
    ctrlKey: false,
    shiftKey: false,
  } as KeyboardEvent
  const keys = effortKeys(undefined, 'access')
  expect(keys.match(event)).toBe('forward')
  expect(keys.match({ ...event, shiftKey: true })).toBeNull()
  expect(keys.match({ ...event, metaKey: false })).toBeNull()
  const rows = accessOptions('en', 'fullAccess')
  expect(rows.map((r) => r.value)).toEqual(['ask', 'autoAcceptEdits', 'auto', 'fullAccess'])
  expect(openChoices(rows, true).index).toBe(0)
  expect(accessOptions('ja', 'ask')[0]?.label).not.toBe('Supervised')
})

test('access defaults respect project and daemon boundaries and require a real acknowledgement', () => {
  const data = new Map<string, string>()
  const storage = {
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => {
      data.set(k, v)
    },
  }
  const prefs = (scope = 'local-test') => accessPreferences(scope, storage)
  importAccessDefaults('local-test', {
    last_runtime_mode: 'plan',
    project_runtime_modes: { a: 'auto', b: 'fullAccess' },
    full_access_acknowledged: 'true',
  })
  expect(prefs().initial('a')).toBe('auto')
  expect(prefs().initial('other')).toBe('ask')
  expect(prefs().initial('b')).toBe('autoAcceptEdits')
  prefs().remember('a', 'fullAccess', false)
  expect(data.size).toBe(0)
  prefs().remember('a', 'fullAccess', true)
  expect(prefs().initial('other')).toBe('fullAccess')
  prefs().remember('c', 'ask', false)
  expect(prefs().initial('other')).toBe('ask')
  expect(prefs().initial('a')).toBe('fullAccess')
  expect(prefs('remote').acknowledged).toBe(false)
  expect(prefs('remote').initial('a')).toBe('autoAcceptEdits')
})

function fixture() {
  const task = newTask('project')
  const state = { active: true, session: { ...task, title: 'Current' }, closed: true }
  const calls: string[] = []
  const saved: AgentSession[] = []
  const target: CompactTarget = {
    task,
    draft: false,
    cwd: '/repo',
    current: () => state.active,
    notify() {},
    observe: async () => {},
    client: {
      connected: true,
      async request({ type }: { type: string }, id: string, runtime?: string) {
        calls.push(type)
        expect(id ?? task.id).toBe(task.id)
        if (type === 'attachSession') return { type: 'sessionRuntime', runtimeId: 'attached' }
        if (type === 'hydrateSession') return { type: 'session', session: state.session }
        expect(type).toBe('closeSession')
        expect(runtime).toBe('attached')
        return { type: state.closed ? 'ack' : 'error' }
      },
    } as unknown as WakuClient,
    saveModelOptions: async (next) => {
      calls.push('save')
      saved.push(next)
    },
  }
  return { target, state, calls, saved }
}

test('mode changes close exactly the current idle runtime before saving refreshed metadata', async () => {
  const { target, state, calls, saved } = fixture()
  expect(await changeAccess(target, 'ask')).toBe(true)
  expect(calls).toEqual(['attachSession', 'hydrateSession', 'closeSession', 'save'])
  expect(saved).toEqual([{ ...state.session, runtime_mode: 'ask' }])
  calls.length = 0
  await changeAccess({ ...target, draft: true }, 'auto')
  expect(calls).toEqual(['save'])
})
test('busy, archived, superseded or concurrently used tasks keep their runtime and mode', async () => {
  const { target, state, calls, saved } = fixture()
  const change = changeAccess(target, 'ask')
  state.active = false
  expect(await change).toBe(false)
  state.active = true
  for (const patch of [
    { status: 'working' as const },
    { archived_at: 1 },
    { runtime_mode: 'auto' as const },
    { id: 'different' },
  ]) {
    state.session = { ...target.task, ...patch }
    await expect(changeAccess(target, 'ask')).rejects.toThrow('changed')
  }
  await withWorkspaceUse(target.task.id, async () => {
    await expect(changeAccess(target, 'auto')).rejects.toThrow('Wait')
  })
  expect(calls).not.toContain('closeSession')
  expect(saved).toHaveLength(0)
})
test('a rejected close blocks the new mode, and sends wait through a successful write', async () => {
  const { target, state, saved } = fixture()
  state.closed = false
  await expect(changeAccess(target, 'ask')).rejects.toThrow('close')
  expect(saved).toHaveLength(0)
  state.closed = true
  const order: string[] = []
  const change = changeAccess(
    {
      ...target,
      saveModelOptions: async () => {
        order.push('saved')
      },
    },
    'ask',
  )
  const submit = withWorkspaceUse(target.task.id, async () => order.push('sent'))
  await Promise.all([change, submit])
  expect(order).toEqual(['saved', 'sent'])
})

test('the access chip keeps the mode label when a VM or cloud replaces its icon', () => {
  const task = newTask('project')
  const enabled = { sandbox_experiment_enabled: true }
  for (const [value, icon] of [
    ['local', 'pencil'],
    ['sandbox', 'container'],
    ['cloud', 'cloud-upload'],
  ] as const) {
    const environments = environmentOptions('en', task, true, enabled, value)
    const menu = accessMenu('en', 'autoAcceptEdits', environments, false)
    expect(menu.icon).toBe(icon)
    expect(menu.label).toBe('Auto-accept edits')
    expect(menu.environmentLabel).toBe(
      value === 'local' ? undefined : value === 'sandbox' ? 'Sandbox VM' : 'Codex Cloud',
    )
    expect(menu.modes.filter((row) => row.selected).map((row) => row.value)).toEqual([
      'autoAcceptEdits',
    ])
  }
  expect(accessMenu('en', 'fullAccess', [], false).icon).toBe('lock-open')
})
test('an idle started task can change access but only reports its environment', () => {
  const environments = environmentOptions(
    'en',
    newTask('project'),
    false,
    { sandbox_experiment_enabled: true },
    'sandbox',
  )
  const idle = accessMenu('en', 'ask', environments, false)
  expect(idle.environments.every((row) => row.disabled)).toBe(true)
  expect(idle.modes.every((row) => !row.disabled)).toBe(true)
  expect(accessMenu('en', 'ask', environments, true).modes.every((row) => row.disabled)).toBe(true)
  expect(effortKeys(undefined, 'access').hint).toBe('⌘.')
})
