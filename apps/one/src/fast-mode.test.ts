import { expect, test } from 'bun:test'
import type { AgentSession, SlashCommand, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { toggleFast } from './fast-mode'
import { saveModelSettings } from './model-settings'
import type { CompactTarget } from './compact-context'

const builtin: SlashCommand = {
  name: 'fast',
  scope: 'Builtin',
  template: null,
  argument_hint: null,
  description: '',
}

function setup(tier = 'priority', current: string | null = null) {
  const task = { ...newTask('project'), service_tier: current }
  const calls: any[] = []
  const notices: string[] = []
  const saved: AgentSession[] = []
  const state = { session: task, active: true, switchAt: '' }
  const client = {
    connected: true,
    async request(req: any) {
      calls.push(req)
      if (req.type === state.switchAt) state.active = false
      switch (req.type) {
        case 'getSettings':
          return { type: 'settings', settings: { provider_binary_overrides: { codex: 'custom' } } }
        case 'workspace':
          return { type: 'workspace', result: { type: 'slashCommands', commands: [builtin] } }
        case 'probeProvider':
          return {
            type: 'providerProbe',
            probe: {
              models: [
                { id: 'other', service_tiers: [] },
                {
                  id: 'selected',
                  is_default: true,
                  service_tiers: tier
                    ? [{ id: tier, label: tier === 'custom' ? 'FAST' : 'Speed' }]
                    : [],
                },
              ],
            },
          }
        case 'hydrateSession':
          return { type: 'session', session: state.session }
        case 'updateTaskMetadata':
          return {
            type: 'taskStateSaved',
            sessions: [
              { ...task, service_tier: req.updates[0].edit.configuration.options.serviceTier },
            ],
          }
        default:
          throw new Error(req.type)
      }
    },
  } as unknown as WakuClient
  const target: CompactTarget = {
    client,
    task,
    cwd: '/worktree',
    draft: false,
    current: () => state.active,
    observe: async () => {},
    notify: (m) => notices.push(m),
    saveModelOptions: async (next) => {
      saved.push(next)
      if (!target.draft) await saveModelSettings(client, next)
    },
  }
  return { target, calls, notices, state, saved }
}

test('typed Fast uses the task catalog and persists the provider tier on its owning daemon', async () => {
  const { target, calls, notices } = setup()
  expect(await toggleFast(target, () => true)).toBe(true)
  expect(calls[1].operation.project_root).toBe('/worktree')
  expect(calls.find((c) => c.type === 'probeProvider').binaryOverride).toBe('custom')
  expect(calls.at(-1).updates[0]).toMatchObject({
    session_id: target.task.id,
    edit: { type: 'configuration', configuration: { options: { serviceTier: 'priority' } } },
  })
  expect(notices).toEqual(['Fast mode enabled'])
})
test('picker respects custom tier IDs and disables to default on drafts without starting a session', async () => {
  for (const id of ['custom', 'fast']) {
    const { target, saved, notices, calls } = setup(id, id)
    target.draft = true
    expect(await toggleFast(target, () => true, builtin)).toBe(true)
    expect(saved[0]?.service_tier).toBe('default')
    expect(notices).toEqual(['Fast mode disabled'])
    expect(calls.map((c) => c.type)).toEqual(['getSettings', 'probeProvider'])
  }
})
test('custom commands and unsupported models fall through', async () => {
  expect(await toggleFast(setup('').target, () => true, builtin)).toBe(false)
  const { target, saved, calls } = setup()
  for (const cmd of [
    { ...builtin, scope: 'User' as const },
    { ...builtin, template: 'review' },
    { ...builtin, scope: 'Project' as const },
  ]) {
    expect(await toggleFast(target, () => true, cmd)).toBe(false)
  }
  expect(saved).toHaveLength(0)
  expect(calls).toHaveLength(0)
})
test('host switches and concurrent configuration changes prevent a stale tier write', async () => {
  for (const step of ['probeProvider', 'hydrateSession', 'changed']) {
    const { target, saved, state } = setup()
    state.switchAt = step
    if (step === 'changed') state.session = { ...state.session, model: 'other' }
    await expect(toggleFast(target, () => true, builtin)).rejects.toThrow('changed')
    expect(saved).toHaveLength(0)
  }
})

test('Fast turns off a packed Fast alias until explicitly re-enabled', async () => {
  const { target, saved } = setup('fast')
  target.draft = true
  target.task.model = 'selected-high-fast'
  expect(await toggleFast(target, () => true, builtin)).toBe(true)
  expect(saved[0]?.service_tier).toBe('default')
  target.task = saved[0]!
  expect(await toggleFast(target, () => true, builtin)).toBe(true)
  expect(saved[1]?.service_tier).toBe('fast')
})
