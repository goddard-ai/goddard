import { expect, test } from 'bun:test'
import type { ProviderModel } from '@waku/client'
import { modelTraits } from './model-traits'
import { newTask, prepareNewTask } from './new-task'
import { effortKeys } from './workspace-keyboard'

const task = newTask('project')
const model: ProviderModel = {
  id: 'alpha',
  name: 'Alpha',
  is_default: true,
  reasoning_efforts: [
    { id: 'low', label: 'Low' },
    { id: 'xhigh', label: 'Host', label_i18n: { key: 'model_option.extra_high' } },
  ],
  default_reasoning_effort: 'low',
  service_tiers: [{ id: 'fast', label: 'Fast' }],
  context_windows: [
    { id: '200k', label: '200K' },
    { id: '1m', label: '1M' },
  ],
  default_context_window: '200k',
}
test('the model chip decodes packed traits, resolves labels and shows a non-default window', () => {
  const packed = { ...task, model: 'alpha-extra-high-fast', context_window: '1m' }
  const menu = modelTraits('en', packed, [model])!
  expect(menu).toMatchObject({ label: 'Extra High · 1M', fast: true, hasEffort: true })
  expect(menu.sections.map((section) => section.title)).toEqual([
    'Reasoning',
    'Service Tier',
    'Context Window',
  ])
  expect(
    menu.sections.map((section) => section.choices.find((row) => row.selected)?.value),
  ).toEqual(['xhigh', 'fast', '1m'])
  expect(modelTraits('ja', packed, [model])?.label).not.toBe(menu.label)
  expect(
    modelTraits(
      'en',
      { ...packed, reasoning_effort: 'low', service_tier: 'default', context_window: 'missing' },
      [model],
    ),
  ).toMatchObject({ label: 'Low', fast: false })
})
test('OpenCode alone offers a reset and explicit Standard overrides a fast default', () => {
  const fast = { ...model, default_service_tier: 'fast' }
  const menu = modelTraits('en', newTask('project', 'openCode'), [fast])!
  expect(menu).toMatchObject({ label: 'Default', fast: true })
  expect(menu.sections[0]?.choices[0]).toMatchObject({ selected: true, value: null })
  expect(modelTraits('en', { ...task, service_tier: 'default' }, [fast])?.fast).toBe(false)
  expect(
    modelTraits('en', task, [model])?.sections[0]?.choices.some((row) => row.value === null),
  ).toBe(false)
})
test('pending Auto hides manual effort until the provider starts', () => {
  const auto = { ...task, auto_route: true }
  const reasoning = { ...model, service_tiers: [], context_windows: [] }
  expect(modelTraits('en', auto, [reasoning])).toBeUndefined()
  const started = prepareNewTask(auto, 'hello').task
  started.turns[0]!.provider_turn_started = true
  expect(modelTraits('en', started, [reasoning])?.label).toBe('Low')
  expect(modelTraits('en', auto, [model])?.sections.map((row) => row.field)).toEqual([
    'service_tier',
    'context_window',
  ])
})
test('tier-only choices keep their label and hide the effort shortcut', () => {
  const priority = {
    ...model,
    reasoning_efforts: [],
    context_windows: [],
    service_tiers: [{ id: 'priority', label: 'FAST' }],
  }
  expect(modelTraits('en', { ...task, service_tier: 'priority' }, [priority])).toMatchObject({
    hasEffort: false,
    fast: true,
    label: 'FAST',
  })
  expect(modelTraits('en', task, [priority])?.label).toBe('Standard')
  expect(modelTraits('en', task, [])).toBeUndefined()
  expect(effortKeys().hint).toBe('⌘E')
})
