import { expect, test } from 'bun:test'
import type { AgentSession, ProviderModel, WakuClient } from '@waku/client'
import type { CompactTarget } from './compact-context'
import { chooseModelTrait, effortLocked } from './model-settings'
import { newTask } from './new-task'
import { effortKeys, effortOptions, openChoices, stepChoice } from './workspace-keyboard'

const model = {
  id: 'alpha',
  name: 'Alpha',
  is_default: true,
  reasoning_efforts: [
    { id: 'low', label: 'Low' },
    { id: 'high', label: 'High' },
    { id: 'xhigh', label: 'Extra high' },
  ],
  default_reasoning_effort: 'high',
  service_tiers: [],
  context_windows: [],
} as ProviderModel

test('effort starts on the explicit, packed or default choice in provider order', () => {
  const task = newTask('project')
  const rows = effortOptions('en', task, [model])
  expect(rows.map((row) => row.value)).toEqual(['low', 'high', 'xhigh'])
  expect(openChoices(rows, false).index).toBe(1)
  expect(openChoices(rows, true).index).toBe(2)
  expect(openChoices(rows, true, -1).index).toBe(0)
  expect(stepChoice(openChoices(rows, true, -1), -1).index).toBe(2)
  const packed = { ...task, model: 'alpha-extra-high-fast' }
  expect(openChoices(effortOptions('en', packed, [model]), true).index).toBe(0)
  expect(effortOptions('en', { ...packed, reasoning_effort: 'low' }, [model])[0]?.selected).toBe(
    true,
  )
  expect(
    effortOptions('en', task, [{ ...model, default_reasoning_effort: null }])[0]?.selected,
  ).toBe(true)
  expect(effortOptions('en', { ...task, model: 'missing' }, [model])).toEqual([])
  expect(effortOptions('en', task, [{ ...model, reasoning_efforts: [] }])).toEqual([])
})

test('only OpenCode can step back to the base default', () => {
  const task = newTask('project', 'openCode')
  const rows = effortOptions('en', task, [model])
  expect(rows[0]).toMatchObject({
    value: null,
    label: 'Default',
    selected: true,
    description: "Use this model's default reasoning effort",
  })
  expect(openChoices(rows, true, -1).index).toBe(3)
  expect(effortOptions('ja', task, [model])[0]?.label).toBe('デフォルト')
  expect(effortOptions('zh-CN', task, [model])[0]?.label).toBe('默认')
})

test('effort chords respect direction, IME and saved composer overrides', () => {
  const event = {
    key: 'e',
    metaKey: true,
    shiftKey: false,
    altKey: false,
    ctrlKey: false,
  } as KeyboardEvent
  const defaults = effortKeys()
  expect(defaults.match(event)).toBe('forward')
  expect(defaults.match({ ...event, shiftKey: true })).toBe('backward')
  expect(defaults.match({ ...event, isComposing: true })).toBeNull()
  const custom = effortKeys(
    new TextEncoder().encode(
      JSON.stringify({
        overrides: [
          {
            command_id: 'model.cycle_effort',
            context: 'ComposerExists && !Terminal',
            operation: 'replace',
            sequence: [['cmd', 'g']],
          },
          { command_id: 'model.cycle_effort_backward', operation: 'unbind' },
        ],
      }),
    ).buffer,
  )
  expect(custom.match(event)).toBeNull()
  expect(custom.match({ ...event, shiftKey: true })).toBeNull()
  expect(custom.match({ ...event, key: 'g' })).toBe('forward')
})

function fixture() {
  const task = {
    ...newTask('project', 'openCode'),
    reasoning_effort: 'high',
    service_tier: 'priority',
  }
  const saved: AgentSession[] = []
  const state = { active: true, hydrated: { ...task, title: 'latest' } as AgentSession, reads: 0 }
  const target: CompactTarget = {
    client: {
      connected: true,
      async request() {
        state.reads++
        return { type: 'session', session: state.hydrated }
      },
    } as unknown as WakuClient,
    task,
    draft: false,
    cwd: '/work',
    current: () => state.active,
    observe: async () => {},
    notify() {},
    saveModelOptions: async (next) => {
      saved.push(next)
    },
  }
  return { state, saved, target }
}

test('existing tasks recheck the owning daemon and drafts change only in memory', async () => {
  const { target, state, saved } = fixture()
  await chooseModelTrait(target, 'reasoning_effort', null)
  expect(saved[0]).toEqual({ ...state.hydrated, reasoning_effort: null })
  await chooseModelTrait({ ...target, draft: true }, 'reasoning_effort', 'low')
  expect(saved[1]).toEqual({ ...target.task, reasoning_effort: 'low' })
  expect(state.reads).toBe(1)
})

test('switching tasks, becoming busy or changing model settings cannot overwrite a task', async () => {
  const { state, target, saved } = fixture()
  const pending = chooseModelTrait(target, 'reasoning_effort', 'low')
  state.active = false
  await pending
  state.active = true
  for (const patch of [
    { status: 'working' as const },
    { service_tier: 'other' },
    { id: 'other' },
    { archived_at: 1 },
  ]) {
    state.hydrated = { ...target.task, ...patch }
    await expect(chooseModelTrait(target, 'reasoning_effort', 'low')).rejects.toThrow(
      'Task settings changed',
    )
  }
  for (const status of ['connecting', 'working', 'waiting', 'background'] as const) {
    expect(effortLocked(status)).toBe(true)
    await chooseModelTrait(
      { ...target, task: { ...target.task, status } },
      'reasoning_effort',
      'low',
    )
  }
  expect(saved).toEqual([])
})

test('service and context picks preserve other hydrated traits and cannot cross visits', async () => {
  const { state, target, saved } = fixture()
  await chooseModelTrait(target, 'service_tier', 'default')
  expect(saved[0]).toEqual({ ...state.hydrated, service_tier: 'default' })
  await chooseModelTrait(target, 'context_window', '1m')
  expect(saved[1]).toEqual({ ...state.hydrated, context_window: '1m' })
  const pending = chooseModelTrait(target, 'context_window', '200k')
  state.active = false
  await pending
  expect(saved).toHaveLength(2)
})
