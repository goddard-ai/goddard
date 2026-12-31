import { composerRouting } from './composer-type-focus'
import { discoverPickerModels } from './model-discovery'
import { expect, test } from 'bun:test'
import type { ProviderModel, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import {
  filterModels,
  modelLabel,
  modelCommandForPrompt,
  modelPickerKeys,
  modelRows,
  movePickerFavorite,
  providerQuery,
  readPickerFavorites,
  togglePickerFavorite,
  type PickerCatalog,
} from './model-picker'

const alpha: ProviderModel = {
  id: 'alpha',
  name: 'Alpha',
  is_default: true,
  reasoning_efforts: [
    { id: 'low', label: 'Low' },
    { id: 'xhigh', label: 'Extra High' },
  ],
  default_reasoning_effort: 'low',
  service_tiers: [{ id: 'fast', label: 'Fast' }],
  context_windows: [],
}
const beta = { ...alpha, id: 'beta', name: 'Beta', reasoning_efforts: [], service_tiers: [] }
const catalog: PickerCatalog = new Map([
  ['codex', [alpha]],
  ['claude', [beta]],
])
const packed = { provider: 'codex', model: 'alpha-extra-high-fast' } as const
const task = { ...newTask('project', 'codex'), model: 'alpha', reasoning_effort: 'low' }

test('model rows expand effort and speed, normalize stars and keep a single selection', () => {
  const rows = modelRows(
    'en',
    task,
    catalog,
    ['auto', packed, packed],
    [{ provider: 'codex', model: 'alpha', effort: 'low' }],
  )
  expect(rows.map((row) => row.section)).toEqual([
    'favorites',
    'recent',
    'claude',
    'codex',
    'codex',
  ])
  expect(rows[0]?.favorite).toBe(1)
  expect(rows[0]?.combo).toEqual({ provider: 'codex', model: 'alpha', effort: 'xhigh', fast: true })
  expect(rows.filter((r) => r.selected)).toEqual([rows[1]!])
  expect(rows[0]?.detail).toBe('Extra High')
  expect(togglePickerFavorite(['auto', packed, packed], rows[0]!.combo, catalog)).toEqual(['auto'])
})

test('stored favorites survive catalog omissions, and unstarred entries stay until close', () => {
  const missing = { provider: 'codex', model: 'missing' } as const
  const slots = readPickerFavorites(JSON.stringify([null, 'auto', missing]), [])
  const row = modelRows('en', task, catalog, slots, [])[0]!
  expect(row.label).toBe('missing')
  expect(row.favorite).toBe(2)
  const next = togglePickerFavorite(slots, row.combo, catalog)
  expect(next).toEqual([null, 'auto'])
  const parked = new Map([[row.key, { combo: row.combo, index: 0 }]])
  expect(modelRows('en', task, catalog, next, [], parked)[0]?.key).toBe(row.key)
  expect(modelRows('en', task, catalog, next, []).some((r) => r.key === row.key)).toBe(false)
  expect(togglePickerFavorite(next, row.combo, catalog)).toEqual([...next, row.combo])
  for (const raw of ['{', '[{"provider":"bogus","model":"invalid"}]', null])
    expect(readPickerFavorites(raw, slots)).toBe(slots)
})

test('search combines text with exact provider and effort filters and toggles the rail', () => {
  const rows = modelRows('en', task, catalog, [], [])
  const q = providerQuery('Alp provider:claude effort:XHIGH fast', 'codex')
  expect(q).toBe('Alp provider:codex effort:XHIGH fast')
  expect(filterModels(rows, q).map((row) => row.combo)).toEqual([
    { provider: 'codex', model: 'alpha', effort: 'xhigh', fast: true },
  ])
  expect(providerQuery(q, 'codex')).toBe('Alp effort:XHIGH fast')
  expect(filterModels(rows, 'provider:cod')).toHaveLength(0)
})

test('pending automatic routing shows the localized label without selecting a concrete model', () => {
  const pending = { ...task, auto_route: true }
  expect(modelLabel('ja', pending, [alpha])).toEqual({ auto: true, label: '自動' })
  expect(modelRows('en', pending, catalog, [], []).some((r) => r.selected)).toBe(false)
  expect(modelLabel('en', task, [alpha]).label).toBe('Alpha')
})

test('physical slash supports both directions and respects composition', () => {
  const keys = modelPickerKeys()
  const event = {
    metaKey: true,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    key: '/',
    code: 'Slash',
  } as KeyboardEvent
  expect(keys.match(event)).toBe('forward')
  expect(keys.match({ ...event, key: '?', shiftKey: true } as KeyboardEvent)).toBe('backward')
  expect(keys.match({ ...event, isComposing: true } as KeyboardEvent)).toBeNull()
})

test('discovery bounds parallel probes, skips disabled providers and ignores mismatched replies', async () => {
  const probes: string[] = []
  let parallel = 0,
    peak = 0
  const client = {
    connected: true,
    async request({
      type,
      provider,
      binaryOverride,
    }: {
      type: string
      provider: string
      binaryOverride?: string
    }) {
      if (type === 'getSettings')
        return {
          type: 'settings',
          settings: {
            disabled_providers: ['claude'],
            provider_binary_overrides: { codex: '/bin/example' },
          },
        }
      probes.push(provider + ' ' + binaryOverride)
      peak = Math.max(peak, ++parallel)
      await Promise.resolve()
      parallel--
      if (provider === 'amp') throw new Error('unavailable')
      return {
        type: 'providerProbe',
        probe: {
          provider: provider === 'codex' || provider === 'claude' ? provider : 'other',
          installed: true,
          models: [alpha],
        },
      }
    },
  } as unknown as WakuClient
  const seen: string[] = []
  await discoverPickerModels(
    client,
    undefined,
    () => true,
    (kind) => seen.push(kind),
  )
  expect(peak).toBe(3)
  expect(probes).toContain('codex /bin/example')
  expect(probes).not.toContain('claude null')
  expect(seen).toEqual(['codex'])
  probes.length = 0
  await discoverPickerModels(
    client,
    'claude',
    () => true,
    (kind) => seen.push(kind),
  )
  expect(probes).toEqual(['claude null'])
  expect(seen).toEqual(['codex', 'claude'])
})

test('dismissal drops in-flight results and prevents the next probe', async () => {
  let live = true
  let probes = 0
  const client = {
    connected: true,
    async request({ type, provider }: { type: string; provider: string }) {
      if (type === 'getSettings') return { type: 'settings', settings: { disabled_providers: [] } }
      probes++
      live = false
      return { type: 'providerProbe', probe: { provider, installed: true, models: [alpha] } }
    },
  } as unknown as WakuClient
  const seen: string[] = []
  await discoverPickerModels(
    client,
    undefined,
    () => live,
    (kind) => seen.push(kind),
  )
  expect(probes).toBe(1)
  expect(seen).toEqual([])
})

test('moving a filtered favorite takes the target slot across Auto and hidden providers', () => {
  const hidden = { provider: 'claude', model: 'beta' } as const
  const low = { provider: 'codex', model: 'alpha', effort: 'low' } as const
  const slots = [packed, 'auto' as const, hidden, low]
  const visible = filterModels(modelRows('en', task, catalog, slots, []), 'provider:codex').filter(
    (row) => row.favorite !== undefined,
  )
  expect(visible.map((row) => row.favorite)).toEqual([0, 3])
  const moved = movePickerFavorite(slots, visible[0]!.favorite!, visible[1]!.favorite!)
  expect(moved).toEqual(['auto', hidden, low, packed])
  expect(movePickerFavorite(moved, 3, 0)).toEqual(slots)
  expect(movePickerFavorite(slots, 1, 3)).toEqual([packed, hidden, low, 'auto'])
  expect(slots[0]).toBe(packed)
  expect(readPickerFavorites(JSON.stringify(moved), [])).toEqual(moved)
})

test('invalid and unchanged drops preserve the slot array', () => {
  const slots = [packed, null, packed]
  for (const target of [-1, 0, 1, 3, NaN, 0.5])
    expect(movePickerFavorite(slots, 0, target)).toBe(slots)
  expect(movePickerFavorite(slots, 1, 2)).toBe(slots)
})

test('a model command belongs to the mounted prompt and its live connection', () => {
  const client = { connected: true } as WakuClient
  const command = { taskId: 'a', client, open() {} }
  const prompt = { taskId: 'a', client }
  expect(modelCommandForPrompt(command, prompt)).toBe(command)
  expect(modelCommandForPrompt(null, prompt)).toBeNull()
  expect(modelCommandForPrompt(command, undefined)).toBeNull()
  expect(modelCommandForPrompt(command, { ...prompt, taskId: 'b' })).toBeNull()
  const replacement = { connected: true } as WakuClient
  expect(modelCommandForPrompt(command, { ...prompt, client: replacement })).toBeNull()
  Object.assign(client, { connected: false })
  expect(modelCommandForPrompt(command, prompt)).toBeNull()
})

test('model picker matches a profile Option chord when macOS sends a symbol', () => {
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        {
          command_id: 'workspace.toggle_model_picker',
          operation: 'replace',
          sequence: [['alt', 'p']],
        },
      ],
    }),
  ).buffer
  const keys = modelPickerKeys(bytes)
  expect(keys.hint).toBe('⌥P')
  expect(
    keys.match({
      key: 'π',
      code: 'KeyP',
      altKey: true,
      shiftKey: false,
      metaKey: false,
      ctrlKey: false,
    } as KeyboardEvent),
  ).toBe('forward')
})

test('model shortcuts and palette commands follow the last focused visible composer', () => {
  const routing = composerRouting()
  const client = { connected: true } as WakuClient
  const main = { taskId: 'main', client, open() {} }
  const panel = { taskId: 'panel', client, open() {} }
  routing.focus(panel)
  const selected = routing.typing(main, panel)
  expect(modelCommandForPrompt(main, selected)).toBeNull()
  expect(modelCommandForPrompt(panel, selected)).toBe(panel)
  expect(modelCommandForPrompt(panel, routing.typing(main))).toBeNull()
  routing.focus()
  expect(modelCommandForPrompt(main, routing.typing(main, panel))).toBe(main)
})
