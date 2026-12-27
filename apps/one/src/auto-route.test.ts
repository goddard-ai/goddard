import { routingDefaults, routingMode } from './routing-defaults'
import {
  importDesktopComposerPreferences,
  readComposerPreferences,
  rememberComposerSession,
  rememberedModelTraits,
} from '@waku/client'
import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { routeDraft, routingReady } from './auto-route'
import { type Settings } from './model-discovery'
import { newTask, prepareNewTask } from './new-task'

const ready = {
  eval: { provider: 'typeSafe' },
  inference: { typeSafe: { credentialConfigured: true } },
  disabled_providers: ['amp'],
}
const task = {
  ...newTask('project', 'codex'),
  auto_route: true,
  model: 'alpha',
  reasoning_effort: 'low',
  service_tier: 'fast',
  context_window: 'large',
}
const check = () => {}
function daemon(decide: () => unknown, settings: unknown = ready) {
  const requests: {
    type: string
    provider?: string
    prompt?: string
    project?: string
    lastUsed?: unknown
    candidates?: unknown
    session?: string
  }[] = []
  const client = {
    connected: true,
    async request(command: (typeof requests)[number], session?: string) {
      requests.push({ ...command, session })
      if (command.type === 'getSettings') return { type: 'settings', settings }
      if (command.type === 'probeProvider') {
        const provider = command.provider
        return {
          type: 'providerProbe',
          probe: {
            provider,
            installed: ['codex', 'deepSeek'].includes(provider!),
            agent_presets: [{ id: 'primary', is_default: true }],
            models:
              provider === 'codex'
                ? [{ id: 'alpha' }]
                : [{ id: 'beta' }, { id: 'delta', is_default: true }],
          },
        }
      }
      if (command.type === 'routeTask') return decide()
      throw new Error('Unexpected request')
    },
  } as unknown as WakuClient
  return { client, requests }
}
test('routing mode and BYOK readiness respect legacy opt-outs, provider and account', () => {
  expect(routingMode({ model_router_enabled: false })).toBe('disabled')
  expect(
    routingMode({ model_router_enabled: false, auto_model_routing: 'show_in_model_picker' }),
  ).toBe('show_in_model_picker')
  expect(routingMode({ auto_model_routing: 'disabled' })).toBe('disabled')
  expect(routingReady(ready as unknown as Settings)).toBe(true)
  for (const [provider, account_id, expected] of [
    ['cloudflare', ' ', false],
    ['cloudflare', 'account', true],
    ['openRouter', 'account', false],
    ['vercelGateway', '', true],
  ] as const) {
    expect(
      routingReady({
        eval: { provider },
        inference: { [provider]: { credentialConfigured: true, config: { account_id } } },
      } as unknown as Settings),
    ).toBe(expected)
  }
})
test('first turn sends just visible text, project name and installed candidates to the owning daemon', async () => {
  const { client, requests } = daemon(() => ({
    type: 'routeDecision',
    decision: { target: { provider: 'deepSeek', effort: 'high' }, reason: 'class-map' },
  }))
  const result = await routeDraft(client, task, 'visible', 'Demo', check)
  expect(requests.find((command) => command.type === 'routeTask')).toEqual({
    type: 'routeTask',
    session: task.id,
    prompt: 'visible',
    project: 'Demo',
    lastUsed: { provider: 'codex', model: 'alpha', effort: 'low' },
    candidates: [
      { provider: 'codex', models: ['alpha'] },
      { provider: 'deepSeek', models: ['beta', 'delta'] },
    ],
  })
  expect(requests.some((command) => command.provider === 'amp')).toBe(false)
  expect(result).toMatchObject({
    auto_route: false,
    provider: 'deepSeek',
    model: 'delta',
    agent_preset: 'primary',
    reasoning_effort: 'high',
    context_window: null,
    service_tier: null,
    route_decision: {
      target: { provider: 'deepSeek', model: 'delta', effort: 'high' },
      reason: 'class-map',
    },
  })
  const prepared = prepareNewTask(result, 'visible')
  expect(prepared.task.route_decision).toEqual(result.route_decision)
  expect(await routeDraft(client, prepared.task, 'visible', 'Demo', check)).toBe(prepared.task)
  expect(requests.filter((command) => command.type === 'routeTask')).toHaveLength(1)
  expect(task.auto_route).toBe(true)
})
test('manual choices bypass routing and same-model routes retain draft traits', async () => {
  const { client, requests } = daemon(() => ({
    type: 'routeDecision',
    decision: { target: { provider: 'codex' }, reason: 'low-class-confidence' },
  }))
  const manual = { ...task, auto_route: false }
  expect(await routeDraft(client, manual, 'text', 'Demo', check)).toBe(manual)
  expect(requests).toHaveLength(0)
  expect(await routeDraft(client, task, 'text', 'Demo', check)).toMatchObject({
    provider: 'codex',
    model: 'alpha',
    service_tier: 'fast',
    reasoning_effort: 'low',
    context_window: 'large',
  })
})
test('a lost credential, failed RPC or ineligible provider falls back without changing the draft', async () => {
  for (const [settings, reply, reason] of [
    [{}, () => undefined, 'route-response-failed'],
    [
      ready,
      () => {
        throw new Error('unavailable')
      },
      'route-response-failed',
    ],
    [
      ready,
      () => ({ type: 'routeDecision', decision: { target: { provider: 'deepSeek' } } }),
      'routed-provider-unavailable',
    ],
  ] as const) {
    const { client, requests } = daemon(reply, settings)
    const result = await routeDraft(
      client,
      { ...task, environment: 'cloud' },
      'text',
      'Demo',
      check,
    )
    expect(result).toMatchObject({
      provider: 'codex',
      auto_route: false,
      model: 'alpha',
      route_decision: { reason },
    })
    if (settings !== ready) expect(requests.map((x) => x.type)).toEqual(['getSettings'])
  }
})
test('navigation during a route stops registration instead of falling back', async () => {
  let stale = false
  const { client } = daemon(() => {
    stale = true
    return { type: 'routeDecision', decision: { target: { provider: 'codex' } } }
  })
  await expect(
    routeDraft(client, task, 'text', 'Demo', () => {
      if (stale) throw new Error('changed')
    }),
  ).rejects.toThrow('changed')
})

function memory() {
  const values = new Map<string, string>()
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
}

test('Auto defaults honor the mode, imported selection and later One picks across restarts', () => {
  const store = memory()
  const defaults = routingDefaults('local')
  defaults.restore(store, { last_auto_route: true })
  expect(defaults.pending('show_in_model_picker')).toBe(true)
  expect(defaults.pending('disabled')).toBe(false)
  defaults.remember(store, 'local', { ...task, auto_route: false })
  const restarted = routingDefaults('local')
  restarted.restore(store, { last_auto_route: true })
  expect(restarted.pending('show_in_model_picker')).toBe(false)
  expect(
    restarted.pending(
      routingMode({ auto_model_routing: 'default_model', model_router_enabled: false }),
    ),
  ).toBe(true)
  restarted.remember(store, 'remote', task)
  const another = routingDefaults('local')
  another.restore(store, { last_auto_route: false })
  expect(another.pending('show_in_model_picker')).toBe(true)
  const isolated = routingDefaults('other')
  isolated.restore(store)
  expect(isolated.pending('show_in_model_picker')).toBe(false)
})

test('a routed result keeps Auto selected with the actual model as a host-specific hint', () => {
  const store = memory()
  const defaults = routingDefaults('desktop')
  const target = { provider: 'claude', model: 'beta' } as const
  defaults.remember(store, 'remote', {
    ...task,
    ...target,
    auto_route: false,
    route_decision: { target, reason: 'class-map' },
  })
  expect(defaults.pending('show_in_model_picker')).toBe(true)
  expect(readComposerPreferences(store, 'remote')).toMatchObject({
    lastProvider: 'claude',
    lastModel: 'beta',
  })
  expect(readComposerPreferences(store, 'local').lastModel).toBeNull()
  defaults.remember(store, 'remote', { ...task, incognito: true, auto_route: false })
  expect(defaults.pending('show_in_model_picker')).toBe(true)
  expect(readComposerPreferences(store, 'remote').lastModel).toBe('beta')
  defaults.remember(store, 'remote', { ...task, model: null, auto_route: false })
  expect(readComposerPreferences(store, 'remote').lastModel).toBeNull()
  expect(defaults.pending('show_in_model_picker')).toBe(false)
})

test('route effort takes precedence over remembered model traits on a provider change', async () => {
  const prefs = rememberComposerSession(readComposerPreferences(null, 'local'), {
    ...task,
    provider: 'deepSeek',
    model: 'beta',
    reasoning_effort: 'medium',
  })
  for (const effort of [null, 'high']) {
    const { client } = daemon(() => ({
      type: 'routeDecision',
      decision: { target: { provider: 'deepSeek', model: 'beta', effort }, reason: 'class-map' },
    }))
    expect(await routeDraft(client, task, 'text', 'Demo', check, prefs)).toMatchObject({
      reasoning_effort: effort ?? 'medium',
      service_tier: 'fast',
      context_window: 'large',
    })
  }
})

test('storage failure never turns a confirmed route into a failed submission', () => {
  const defaults = routingDefaults('desktop')
  const broken = () => {
    throw new Error('storage unavailable')
  }
  const store = { getItem: broken, setItem: broken }
  defaults.restore(store, { last_auto_route: false })
  defaults.remember(store, 'remote', task)
  expect(defaults.pending('show_in_model_picker')).toBe(true)
})

test('desktop import pairs the last Auto pick with its original provider and per-model hints only once', () => {
  const store = memory()
  const legacy = {
    last_provider: 'goose',
    last_auto_route: true,
    last_model: 'alpha',
    last_reasoning_effort: 'medium',
    last_service_tier: 'fast',
    last_context_window: 'large',
    remembered_model_traits: [
      { provider: 'claude', model: 'beta', reasoning_effort: 'high', service_tier: 'fast' },
      { provider: 'bogus', model: 'oops' },
      null,
    ],
  }
  const defaults = routingDefaults('local')
  defaults.restore(store, legacy)
  importDesktopComposerPreferences(store, 'local', legacy)
  expect(defaults.pending('show_in_model_picker')).toBe(true)
  const prefs = readComposerPreferences(store, 'local')
  expect(prefs).toMatchObject({
    lastProvider: 'goose',
    lastModel: 'alpha',
    lastReasoningEffort: 'medium',
    lastServiceTier: 'fast',
    lastContextWindow: 'large',
  })
  expect(Object.keys(prefs.modelTraits)).toHaveLength(1)
  expect(rememberedModelTraits(prefs, 'claude', 'beta')).toEqual({
    reasoningEffort: 'high',
    serviceTier: 'fast',
    contextWindow: null,
  })
  defaults.remember(store, 'local', { ...task, model: 'changed', auto_route: false })
  importDesktopComposerPreferences(store, 'local', legacy)
  expect(readComposerPreferences(store, 'local').lastModel).toBe('changed')
  expect(readComposerPreferences(store, 'remote').lastModel).toBeNull()
})
