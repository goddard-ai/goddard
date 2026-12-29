import { expect, test } from 'bun:test'
import type { Command, DaemonSettings, ProviderModel, WakuClient } from '@waku/client'
import { settingJump } from './settings-search'
import {
  jevTabs,
  jevTabLink,
  routingTarget,
  jevMatches,
  jevValues,
  routeChoices,
  routeEntry,
  saveJev,
  testJev,
} from './jev-settings'
import { routingDefaults } from './routing-defaults'
import type { PickerCatalog } from './model-picker'

const fresh = () =>
  ({
    disabled_providers: [],
    keep_awake: true,
    eval: { provider: 'typeSafe' },
    inference: { typeSafe: { credentialConfigured: true, config: {} } },
    route_classes: { easy: { provider: 'claude', model: 'alpha' } },
    provider_route_classes: { codex: { medium: { provider: 'codex', model: 'beta' } } },
  }) as unknown as DaemonSettings
function fixture() {
  const settings = fresh()
  const calls: Command[] = []
  const client = {
    connected: true,
    async request(command: Command) {
      calls.push(command)
      if (command.type === 'getSettings') return { type: 'settings', settings }
      if (command.type === 'testEvalConnection')
        return { type: 'evaluation', evaluation: { model: 'jev', latencyMs: 40 } }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  return { client, calls, settings }
}
test('backend uses the daemon credential status and tests only on explicit request', async () => {
  const { client, calls, settings } = fixture()
  const previous = jevValues(settings)
  expect(previous.ready).toBe(true)
  const next = await saveJev(client, previous, { backend: 'cloudflare' }, () => true)
  expect(next.ready).toBe(false)
  expect(calls.map((row) => row.type)).toEqual(['getSettings', 'updateSettings'])
  expect(await testJev(client, next.backend)).toEqual({ model: 'jev', latency: 40 })
  expect(calls[2]).toEqual({
    type: 'testEvalConnection',
    settings: {
      provider: 'cloudflare',
      typesafeApiKey: null,
      vercelApiKey: null,
      vercelTeamId: null,
      cloudflareAccountId: null,
      cloudflareApiToken: null,
    },
  })
})

test('global edits preserve concurrent unrelated changes and never mutate the settings broadcast', async () => {
  const { client, calls, settings } = fixture()
  const previous = jevValues(fresh())
  settings.keep_awake = false
  const next = await saveJev(
    client,
    previous,
    { tier: 'easy', target: { provider: 'codex', model: 'beta', effort: 'high' } },
    () => true,
  )
  expect(routeEntry(next, { tier: 'easy' })).toEqual({
    provider: 'codex',
    model: 'beta',
    effort: 'high',
  })
  expect(routeEntry(next, { scope: 'codex', tier: 'medium' })).toEqual({
    provider: 'codex',
    model: 'beta',
  })
  expect(calls[1]).toMatchObject({ type: 'updateSettings', settings: { keep_awake: false } })
  expect(settings.route_classes?.easy?.provider).toBe('claude')
})
test('clearing the last scoped override removes the empty map but preserves the global route', async () => {
  const { client, settings } = fixture()
  const next = await saveJev(
    client,
    jevValues(settings),
    { scope: 'codex', tier: 'medium', target: null },
    () => true,
  )
  expect(next.local).toEqual({})
  expect(next.global).toEqual(settings.route_classes!)
})
test('stale, disabled, wrong-provider and detached changes never write', async () => {
  const { client, calls, settings } = fixture()
  const previous = jevValues(fresh())
  settings.route_classes!.easy = { provider: 'codex' }
  settings.disabled_providers = ['claude']
  await expect(
    saveJev(client, previous, { tier: 'easy', target: null }, () => true),
  ).rejects.toThrow('changed')
  await expect(
    saveJev(client, previous, { tier: 'hard', target: { provider: 'claude' } }, () => true),
  ).rejects.toThrow('unavailable')
  await expect(
    saveJev(
      client,
      previous,
      { tier: 'hard', scope: 'claude', target: { provider: 'codex' } },
      () => true,
    ),
  ).rejects.toThrow('unavailable')
  await expect(
    saveJev(client, previous, { backend: 'vercelGateway' }, () => false),
  ).rejects.toThrow('changed')
  expect(calls.every((command) => command.type === 'getSettings')).toBe(true)
})
test('class picker includes defaults and efforts, folding fast variants into a single rule', () => {
  const model = {
    id: 'alpha',
    name: 'Alpha',
    is_default: true,
    reasoning_efforts: [
      { id: 'low', label: 'Low' },
      { id: 'high', label: 'High' },
    ],
    service_tiers: [{ id: 'fast', label: 'Fast' }],
    context_windows: [],
  } as ProviderModel
  const catalog: PickerCatalog = new Map([
    ['codex', [model]],
    ['claude', []],
  ])
  const star = { provider: 'codex', model: 'alpha', effort: 'high', fast: true } as const
  const choices = routeChoices('en', catalog, [star], [], '')
  expect(choices.map((row) => row.target)).toEqual([
    null,
    { provider: 'codex', model: 'alpha', effort: 'high' },
    { provider: 'claude' },
    { provider: 'codex' },
    { provider: 'codex', model: 'alpha', effort: 'low' },
  ])
  expect(routeChoices('en', catalog, [star], [], '', 'claude').map((row) => row.target)).toEqual([
    null,
    { provider: 'claude' },
  ])
  expect(routeChoices('en', catalog, [star], [], 'effort:high')).toHaveLength(1)
  expect(jevMatches('en', 'Jev routing')).toBe(true)
  expect(jevMatches('en', 'not-an-option')).toBe(false)
})
test('desktop routing mode overrides import, clears pending Auto when disabled and survives a restart', () => {
  const state = new Map<string, string>()
  const store = {
    getItem: (key: string) => state.get(key) ?? null,
    setItem: (key: string, value: string) => {
      state.set(key, value)
    },
  }
  const defaults = routingDefaults('profile')
  defaults.restore(store, { last_auto_route: true })
  expect(defaults.setMode(store, 'disabled')).toBe(true)
  expect(defaults.pending('show_in_model_picker')).toBe(false)
  const restarted = routingDefaults('profile')
  restarted.restore(store, { last_auto_route: true })
  expect(restarted.mode(store, 'default_model')).toBe('disabled')
  expect(restarted.pending('show_in_model_picker')).toBe(false)
  expect(restarted.setMode(store, 'default_model')).toBe(true)
  expect(restarted.mode(store, 'disabled')).toBe('default_model')
  expect(routingDefaults('other').mode(store, 'show_in_model_picker')).toBe('show_in_model_picker')
  expect(defaults.setMode(null, 'disabled')).toBe(false)
})

test('Jev result titles select their owning tab only on activation', () => {
  const visited: string[] = []
  const links = jevTabs.map((tab) => jevTabLink((next) => visited.push(next), tab)('action/retry'))
  expect(visited).toEqual([])
  expect(new Set(links.map((link) => link.target)).size).toBe(3)
  for (const link of links) link.onVisit()
  expect(visited).toEqual(['suggestions', 'automation', 'usage'])
})

test('Jev jumps distinguish duplicate rule names and repeated routing labels', () => {
  const prompt = jevTabLink(() => {}, 'automation')
  const destinations = [
    prompt('prompt/first').target,
    prompt('prompt/second').target,
    routingTarget(undefined, 'easy'),
    routingTarget('codex', 'easy'),
    routingTarget('claude', 'easy'),
    routingTarget('claude', 'hard'),
  ]
  for (const target of destinations) {
    const jump = settingJump('jev', target)
    const revealed: string[] = []
    for (const id of destinations) {
      jump.bind('jev', id, {
        scrollIntoView: () => {
          revealed.push(id)
        },
      })
    }
    jump.reveal('jev')
    expect(revealed).toEqual([target])
  }
})
