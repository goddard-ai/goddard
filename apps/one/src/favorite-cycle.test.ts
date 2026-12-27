import { expect, test } from 'bun:test'
import type { ProviderModel, ProviderKind } from '@waku/client'
import { favoriteCycleOptions, currentCombo, recentModels } from './favorite-cycle'
import { favoriteSlots, favoritePatch, favoriteKeys } from './model-favorites'
import { newTask } from './new-task'
import { effortKeys, openChoices } from './workspace-keyboard'

const model = {
  id: 'alpha',
  name: 'Alpha',
  sub_provider: 'OpenAI',
  is_default: true,
  reasoning_efforts: [
    { id: 'low', label: 'Low' },
    { id: 'xhigh', label: 'Extra high' },
  ],
  service_tiers: [{ id: 'fast', label: 'Fast' }],
  context_windows: [],
} as ProviderModel
const star = { provider: 'codex', model: 'alpha' } as const
const packed = { ...star, model: 'alpha-extra-high-fast' }
const fast = { ...star, effort: 'xhigh', fast: true }
const other = { provider: 'claude', model: 'beta' } as const
const task = newTask('p')
const catalogs = new Map<ProviderKind, { models: ProviderModel[]; enabled: boolean }>([
  ['codex', { models: [model], enabled: true }],
  ['claude', { models: [], enabled: false }],
])
const hints = favoriteKeys().hints

test('cycle folds packed stars, skips disabled providers and appends one distinct recent use', () => {
  const rows = favoriteCycleOptions(
    'en',
    task,
    false,
    ['auto', star, other, packed, fast],
    [other, fast, star, { ...star, model: 'unused' }],
    catalogs,
    hints,
  )
  expect(rows.map((r) => [r.combo.effort, r.selected, r.hint])).toEqual([
    ['low', true, hints.get(1)],
    ['xhigh', false, hints.get(3)],
    [null, false, undefined],
  ])
  expect(rows[1]).toMatchObject({ subtitle: 'OpenAI · Codex', detail: 'Extra high', combo: fast })
  expect(rows[0]?.hint).toBeTruthy()
  expect(openChoices(rows, true).index).toBe(1)
  expect(openChoices(rows, true, -1).index).toBe(2)
  expect(favoritePatch(task, rows[2]!.combo, [model], new Map(), false).reasoning_effort).toBeNull()
})
test('locked provider stays eligible even if disabled and no other provider can be chosen', () => {
  const rows = favoriteCycleOptions(
    'en',
    newTask('p', 'claude'),
    true,
    [star, other],
    [fast],
    catalogs,
    hints,
  )
  expect(rows.map((r) => r.combo.provider)).toEqual(['claude'])
})
test('session traits honor explicit defaults and packed aliases including OpenCode reset', () => {
  const current = { ...task, model: packed.model }
  expect(currentCombo(current, [model])).toEqual(fast)
  expect(
    currentCombo({ ...current, service_tier: 'default', reasoning_effort: 'low' }, [model]),
  ).toEqual({ ...star, effort: 'low', fast: false })
  expect(currentCombo(newTask('p', 'openCode'), [model])?.effort).toBeNull()
})
test('history keeps newest speed per effort, excludes malformed rows and caps at 32', () => {
  const items = Array.from({ length: 40 }, (_, i) => ({ ...star, model: String(i) }))
  const history = recentModels([fast], [null, { ...fast, fast: false }, star, ...items])
  expect(history).toHaveLength(32)
  expect(history[0]).toEqual(fast)
  expect(history[1]?.model).toBe('alpha')
  expect(
    favoriteCycleOptions(
      'en',
      task,
      false,
      favoriteSlots({ favorite_models: items }, Infinity),
      [],
      catalogs,
      hints,
    )[9],
  ).toMatchObject({ hint: undefined })
})
test('Option Tab cycles in both directions without intercepting ordinary Tab', () => {
  const keys = effortKeys(undefined, 'favorites')
  const tab = {
    key: 'Tab',
    altKey: true,
    metaKey: false,
    ctrlKey: false,
    shiftKey: false,
  } as KeyboardEvent
  expect(keys.match(tab)).toBe('forward')
  expect(keys.match({ ...tab, shiftKey: true })).toBe('backward')
  expect(keys.match({ ...tab, altKey: false })).toBeNull()
})
