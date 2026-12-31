import { expect, test } from 'bun:test'
import type { AgentSession, ProviderModel, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import {
  favoriteKeys,
  dispatchFavorite,
  favoritePatch,
  favoriteSlots,
  rememberedWindows,
  resolveFavorite,
} from './model-favorites'

const star = { provider: 'codex', model: 'alpha' } as const
const model = {
  id: 'alpha',
  name: 'Alpha',
  is_default: true,
  reasoning_efforts: [
    { id: 'low', label: 'Low' },
    { id: 'xhigh', label: 'Extra high' },
  ],
  default_reasoning_effort: 'low',
  service_tiers: [{ id: 'fast', label: 'Fast' }],
  context_windows: [],
} as ProviderModel

test('desktop favorites preserve Auto and malformed slots without shifting shortcuts', () => {
  const slots = favoriteSlots({
    favorite_models: [
      star,
      { ...star, provider: '__proto__' },
      null,
      { ...star, fast: 'yes' },
      star,
    ],
    auto_favorite_position: 1,
  })
  expect(slots.map((row) => (row && row !== 'auto' ? row.model : row))).toEqual([
    'alpha',
    'auto',
    null,
    null,
    null,
    'alpha',
  ])
  expect(favoriteSlots({ favorite_models: Array(14).fill(star) })).toHaveLength(9)
  expect(favoriteSlots(null)).toEqual([])
})

test('Option digits map by physical key, with rebinding, repeats and IME respected', () => {
  const event = {
    key: '¡',
    code: 'Digit1',
    ctrlKey: false,
    altKey: true,
    metaKey: true,
    shiftKey: false,
  }
  const defaults = favoriteKeys()
  expect(defaults.match(event)).toBe(0)
  expect(defaults.match({ ...event, code: 'Digit9' })).toBe(8)
  expect(defaults.match({ ...event, repeat: true })).toBe('prefix')
  expect(defaults.match({ ...event, isComposing: true })).toBeNull()
  expect(defaults.match({ ...event, altKey: false, key: '1' })).toBeNull()
  const custom = favoriteKeys(
    new TextEncoder().encode(
      JSON.stringify({
        overrides: [
          { command_id: 'model.favorite.1', operation: 'unbind' },
          {
            command_id: 'model.favorite.3',
            operation: 'replace',
            context: 'ComposerExists && !Terminal',
            sequence: [['cmd', 'g'], ['m']],
          },
        ],
      }),
    ).buffer,
  )
  expect(custom.match(event)).toBeNull()
  expect(custom.match({ ...event, key: 'g', code: 'KeyG', altKey: false })).toBe('prefix')
  expect(custom.match({ ...event, key: 'm', code: 'KeyM', altKey: false, metaKey: false })).toBe(2)
})

test('packed favorites restore the catalog model, effort, tier and its own context window', () => {
  const task = { ...newTask('project', 'claude'), agent_preset: 'prior', auto_route: true }
  const windows = rememberedWindows({
    remembered_model_traits: [
      { ...star, context_window: 'large' },
      { ...star, provider: 'claude', context_window: 'small' },
    ],
  })
  const packed = { ...star, model: 'alpha-extra-high-fast' }
  expect(favoritePatch(task, packed, [model], windows)).toEqual({
    ...star,
    reasoning_effort: 'xhigh',
    service_tier: 'fast',
    context_window: 'large',
    auto_route: false,
    route_decision: null,
    agent_preset: null,
  })
  expect(favoritePatch(task, { ...packed, effort: 'low' }, [model], windows).reasoning_effort).toBe(
    'low',
  )
  expect(
    favoritePatch({ ...task, ...star, context_window: 'current' }, star, [model], windows),
  ).toMatchObject({
    context_window: 'current',
    reasoning_effort: 'low',
    service_tier: null,
    agent_preset: 'prior',
  })
})

function fixture() {
  const task = newTask('project')
  const calls: string[] = []
  const state = {
    latest: { ...task } as AgentSession,
    disabled: false,
    installed: true,
    active: true,
    stop: '',
  }
  const client = {
    connected: true,
    async request(req: { type: string; provider?: string }) {
      calls.push(req.type)
      if (req.type === state.stop) state.active = false
      if (req.type === 'getSettings')
        return {
          type: 'settings',
          settings: { disabled_providers: state.disabled ? ['codex'] : [] },
        }
      if (req.type === 'probeProvider')
        return {
          type: 'providerProbe',
          probe: { provider: req.provider, installed: state.installed, models: [model] },
        }
      if (req.type === 'hydrateSession') return { type: 'session', session: state.latest }
      throw new Error(req.type)
    },
  } as unknown as WakuClient
  return {
    calls,
    state,
    task,
    choose: (draft = false) =>
      resolveFavorite(client, task, draft, star, new Map(), () => state.active),
  }
}

test('draft picks skip disabled and missing providers without hydrating or starting a session', async () => {
  const { state, choose, calls } = fixture()
  state.disabled = true
  expect(await choose(true)).toBeUndefined()
  expect(calls).toEqual(['getSettings'])
  state.disabled = false
  state.installed = false
  expect(await choose(true)).toBeUndefined()
  state.installed = true
  expect((await choose(true))?.patch.model).toBe('alpha')
  expect(calls).not.toContain('hydrateSession')
})

test('only a session locked to the provider may keep using it after it is disabled', async () => {
  const { state, choose } = fixture()
  state.disabled = true
  expect(await choose()).toBeUndefined()
  state.latest.provider_session_id = 'conversation'
  expect((await choose())?.patch.model).toBe('alpha')
})

test('late probes and stale or busy sessions never produce a configuration update', async () => {
  for (const stop of ['getSettings', 'probeProvider', 'hydrateSession']) {
    const { state, choose, calls } = fixture()
    state.stop = stop
    expect(await choose()).toBeUndefined()
    expect(calls.at(-1)).toBe(stop)
  }
  const { state, choose } = fixture()
  state.latest.status = 'working'
  await expect(choose()).rejects.toThrow('Task settings changed')
  state.latest.status = 'idle'
  state.latest.model = 'another'
  await expect(choose()).rejects.toThrow('Task settings changed')
})

test('a different provider cannot silently replace a started conversation', async () => {
  const { state, task, choose } = fixture()
  task.provider = state.latest.provider = 'claude'
  state.latest.provider_session_id = 'existing'
  await expect(choose()).rejects.toThrow('conversation compaction')
  expect((await choose(true))?.patch.provider).toBe('codex')
})

test('a picker favorite closes the armed choice before selection and ignores empty slots', () => {
  const actions: string[] = []
  const profile = favoriteKeys()
  const press = (digit: number, flags: Partial<KeyboardEvent> = {}) =>
    dispatchFavorite(
      profile,
      {
        key: '¡',
        code: 'Digit' + digit,
        ctrlKey: false,
        shiftKey: false,
        altKey: true,
        metaKey: true,
        preventDefault: () => actions.push('prevent'),
        stopImmediatePropagation: () => actions.push('stop'),
        ...flags,
      } as KeyboardEvent,
      [star, null, 'auto'],
      (favorite) => actions.push(favorite === 'auto' ? 'auto' : favorite.model),
      { dismiss: () => actions.push('dismiss') },
    )
  expect(press(2)).toBe(false)
  expect(press(1, { isComposing: true })).toBe(false)
  expect(press(1, { defaultPrevented: true })).toBe(false)
  expect(actions).toEqual([])
  expect(press(1)).toBe(true)
  expect(press(1, { repeat: true })).toBe(true)
  expect(press(3)).toBe(true)
  expect(actions).toEqual([
    'prevent',
    'stop',
    'dismiss',
    'alpha',
    'prevent',
    'stop',
    'prevent',
    'stop',
    'dismiss',
    'auto',
  ])
})

test('a blocked workspace prefix cannot finish in another picker', () => {
  const profile = favoriteKeys(
    new TextEncoder().encode(
      JSON.stringify({
        overrides: [
          { command_id: 'model.favorite.1', operation: 'replace', sequence: [['cmd', 'g'], ['m']] },
        ],
      }),
    ).buffer,
  )
  const actions: string[] = []
  const press = (key: string, blocked = false) =>
    dispatchFavorite(
      profile,
      {
        key,
        metaKey: key === 'g',
        ctrlKey: false,
        altKey: false,
        shiftKey: false,
        preventDefault() {},
        stopImmediatePropagation() {},
      } as KeyboardEvent,
      [star],
      () => actions.push('select'),
      {
        blocked: () => blocked,
        dismiss: () => actions.push('dismiss'),
      },
    )
  expect(press('g', true)).toBe(false)
  expect(press('m')).toBe(false)
  expect(press('g')).toBe(true)
  expect(actions).toEqual([])
  expect(press('m')).toBe(true)
  expect(actions).toEqual(['dismiss', 'select'])
})
