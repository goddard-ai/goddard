import { setupSteps, setups } from './coding-setup'
import { test, expect } from 'bun:test'
import type { AgentSession, DaemonSettings, ProviderKind, WakuClient } from '@waku/client'
import {
  codingValues,
  matchingCoding,
  moveDisabledDefault,
  moveDisabledDrafts,
  saveCodingProvider,
} from './coding-providers'
import { discoverPickerModels, probeProviders, providerKinds } from './model-discovery'
import { readComposerPreferences, writeComposerPreferences } from '@waku/client'

const initial = {
  disabled_providers: ['amp'],
  provider_binary_overrides: { amp: '/amp' },
  keep_awake: true,
} as DaemonSettings
const before = codingValues(initial)
function fixture(settings = initial, ack = true) {
  const writes: DaemonSettings[] = []
  const client = {
    connected: true,
    async request(command: any) {
      if (command.type === 'getSettings') return { type: 'settings', settings }
      if (command.type === 'updateSettings') {
        writes.push(command.settings)
        return { type: ack ? 'ack' : 'error' }
      }
      throw new Error()
    },
  } as unknown as WakuClient
  return { client, writes }
}

test('coding agents use desktop aliases and search saved paths and disabled status', () => {
  expect(matchingCoding('en', 'coding agents')).toHaveLength(17)
  expect(matchingCoding('en', 'cursor-agent')).toEqual(['cursor'])
  expect(matchingCoding('en', 'dsh')).toEqual(['deepSeek'])
  expect(matchingCoding('en', 'disabled /amp', before)).toEqual(['amp'])
  expect(codingValues({} as DaemonSettings)).toEqual({ disabled: [], paths: {} })
})

test('path edits trim, reset, and preserve concurrent unrelated daemon settings', async () => {
  const f = fixture({ ...initial, keep_awake: false })
  const updated = await saveCodingProvider(
    f.client,
    before,
    { coding: 'codex', path: ' /new path ' },
    () => true,
  )
  expect(updated).toEqual({
    ...initial,
    keep_awake: false,
    provider_binary_overrides: { amp: '/amp', codex: '/new path' },
  })
  const reset = await saveCodingProvider(f.client, before, { coding: 'amp', path: ' ' }, () => true)
  expect(reset.provider_binary_overrides).toEqual({})
  await saveCodingProvider(f.client, before, { coding: 'amp', path: ' /amp ' }, () => true)
  expect(f.writes).toHaveLength(2)
  expect(initial.provider_binary_overrides).toEqual({ amp: '/amp' })
})

test('stale ownership or conflicting field changes abort before updates and non-ack fails', async () => {
  const f = fixture({
    ...initial,
    disabled_providers: [],
    provider_binary_overrides: { amp: '/other' },
  })
  await expect(
    saveCodingProvider(f.client, before, { coding: 'amp', enabled: true }, () => true),
  ).rejects.toThrow()
  await expect(
    saveCodingProvider(f.client, before, { coding: 'amp', path: '' }, () => true),
  ).rejects.toThrow()
  await expect(
    saveCodingProvider(f.client, before, { coding: 'pi', enabled: false }, () => false),
  ).rejects.toThrow()
  expect(f.writes).toHaveLength(0)
  await expect(
    saveCodingProvider(
      fixture(initial, false).client,
      before,
      { coding: 'pi', enabled: false },
      () => true,
    ),
  ).rejects.toThrow()
})

test('disable and re-enable change only the selected agent', async () => {
  const f = fixture()
  const next = await saveCodingProvider(
    f.client,
    before,
    { coding: 'codex', enabled: false },
    () => true,
  )
  expect(next.disabled_providers).toEqual(['amp', 'codex'])
  const restored = await saveCodingProvider(
    fixture(next).client,
    codingValues(next),
    { coding: 'codex', enabled: true },
    () => true,
  )
  expect(restored).toEqual(initial)
})

test('fallback resets the remembered choice and editable drafts only for this daemon', () => {
  let data: string | null = null
  const storage = {
    getItem: () => data,
    setItem: (_: string, v: string) => {
      data = v
    },
  }
  const prefs = {
    ...readComposerPreferences(storage, 'host'),
    lastModel: 'old',
    lastServiceTier: 'fast',
  }
  for (const owner of ['host', 'other']) writeComposerPreferences(storage, owner, prefs)
  const disabled: ProviderKind[] = ['antigravity', 'codex']
  moveDisabledDefault(storage, 'host', disabled)
  expect(readComposerPreferences(storage, 'host')).toEqual({
    ...prefs,
    lastProvider: 'amp',
    lastModel: null,
    lastServiceTier: null,
  })
  expect(readComposerPreferences(storage, 'other')).toEqual(prefs)
  const task = {
    provider: 'codex',
    model: 'old',
    reasoning_effort: 'high',
    agent_preset: 'old',
    project_id: 'p',
  } as AgentSession
  const drafts = { edit: task, started: task, other: { ...task, provider: 'pi' as const } }
  const next = moveDisabledDrafts(drafts, disabled, (id) => id === 'started')
  expect(next.edit).toMatchObject({
    provider: 'amp',
    model: null,
    reasoning_effort: null,
    agent_preset: null,
    project_id: 'p',
  })
  expect(next.started).toBe(task)
  expect(next.other).toBe(drafts.other)
  expect(moveDisabledDrafts(drafts, providerKinds, () => false)).toBe(drafts)
})

test('probe pool checks disabled agents, isolates failures, and keeps locked pickers available', async () => {
  const calls: any[] = []
  const client = {
    connected: true,
    async request(c: any) {
      if (c.type === 'getSettings') return { type: 'settings', settings: initial }
      calls.push(c)
      if (c.provider === 'pi') throw new Error()
      return {
        type: 'providerProbe',
        version: '1',
        probe: {
          provider: c.provider,
          installed: c.provider !== 'claude',
          models: [],
          agent_presets: [],
        },
      }
    },
  } as unknown as WakuClient
  const seen: Record<string, boolean | null> = {}
  await probeProviders(
    client,
    ['pi', 'amp', 'claude'],
    before.paths,
    true,
    () => true,
    (kind, result) => {
      seen[kind] = result?.probe.installed ?? null
    },
  )
  expect(seen).toEqual({ pi: null, amp: true, claude: false })
  expect(calls[1]).toMatchObject({ provider: 'amp', probeVersion: true, binaryOverride: '/amp' })
  const accepted: ProviderKind[] = []
  await discoverPickerModels(
    client,
    undefined,
    () => true,
    (kind) => accepted.push(kind),
  )
  expect(accepted).not.toContain('amp')
  expect(accepted).not.toContain('claude')
  await discoverPickerModels(
    client,
    'amp',
    () => true,
    (kind) => accepted.push(kind),
  )
  expect(accepted).toContain('amp')
  expect(calls.at(-1).probeVersion).toBe(false)
  let current = true
  const stale = probeProviders(
    client,
    providerKinds,
    {},
    true,
    () => current,
    () => {
      throw new Error('stale result')
    },
  )
  current = false
  await stale
})

test('all setup actions mirror the desktop provider commands without executing them', async () => {
  const rust = await Bun.file(
    new URL('../../../crates/waku-protocol/src/model.rs', import.meta.url),
  ).text()
  const entries = [...rust.matchAll(/Self::(\w+) => ProviderSetup \{([\s\S]*?)\n\s*\},/g)]
  expect(entries).toHaveLength(providerKinds.length)
  for (const [, variant, body] of entries) {
    const kind = (variant[0].toLowerCase() + variant.slice(1)) as ProviderKind
    const fields = Object.fromEntries(
      [...body.matchAll(/(\w+): (?:Some\()?"([^"]+)"/g)].map(([, key, value]) => [key, value]),
    )
    expect({ ...setups[kind] } as Record<string, string>).toEqual(fields)
    expect(setupSteps(kind, false)[0]).toEqual({
      label: 'providers.install_label',
      command: fields.install,
    })
    expect(setupSteps(kind, true)[0]).toEqual({
      label: 'providers.update_label',
      command: fields.update ?? fields.install,
    })
    expect(setupSteps(kind, true).slice(1)).toEqual(
      fields.sign_in ? [{ label: 'providers.sign_in_label', command: fields.sign_in }] : [],
    )
  }
})
