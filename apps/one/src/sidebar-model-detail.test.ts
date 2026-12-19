import { expect, test } from 'bun:test'
import type { ProviderModel, WakuClient } from '@waku/client'
import {
  sidebarCatalogModel,
  sidebarModelDetail,
  sidebarProviderModels,
} from './sidebar-model-detail'
import { providerMarks } from './provider-marks'

const model = {
  id: 'model',
  name: 'Model Name',
  is_default: true,
  reasoning_efforts: [{ id: 'high', label: 'High' }],
  service_tiers: [],
  context_windows: [],
} as ProviderModel

test('desktop provider marks all contain drawable paths', () => {
  for (const mark of Object.values(providerMarks)) {
    expect(mark.viewBox).toBeTruthy()
    expect(mark.paths.length).toBeGreaterThan(0)
  }
})

test('sidebar model detail resolves model and effort with provider fallback', () => {
  expect(
    sidebarModelDetail({ provider: 'codex', model: 'model', reasoning_effort: 'high' }, [model]),
  ).toEqual({ label: 'Model Name · High', icon: 'openai' })
  expect(
    sidebarModelDetail({ provider: 'claude', model: null, reasoning_effort: null }, [model]).label,
  ).toBe('Model Name')
  expect(
    sidebarModelDetail({ provider: 'claude', model: 'unknown', reasoning_effort: 'high' }, [])
      .label,
  ).toBe('unknown')
  expect(
    sidebarModelDetail({ provider: 'claude', model: null, reasoning_effort: null }, []).label,
  ).toBe('Claude')
})

test('packed models resolve aliases, longest base and supported effort like the daemon', () => {
  const catalog = [
    { ...model, id: 'default', name: 'Default', reasoning_efforts: [] },
    {
      ...model,
      id: 'grok-4.6',
      name: 'Grok',
      reasoning_efforts: [
        { id: 'high', label: 'High' },
        { id: 'xhigh', label: 'Extra High' },
      ],
    },
    {
      ...model,
      id: 'claude-sonnet-4-6',
      name: 'Sonnet',
      reasoning_efforts: [{ id: 'medium', label: 'Medium' }],
    },
  ]
  expect(sidebarCatalogModel(catalog, 'auto', 'cursor')?.model.id).toBe('default')
  expect(sidebarCatalogModel(catalog, 'auto', 'grok')).toBeUndefined()
  expect(
    sidebarModelDetail(
      { provider: 'cursor', model: 'cursor-grok-4.6-xhigh-fast', reasoning_effort: null },
      catalog,
    ).label,
  ).toBe('Grok · Extra High')
  expect(
    sidebarModelDetail(
      { provider: 'cursor', model: 'claude-4.6-sonnet-medium-thinking', reasoning_effort: null },
      catalog,
    ).label,
  ).toBe('Sonnet · Medium')
  expect(
    sidebarModelDetail(
      { provider: 'grok', model: 'grok-4.6-thinking-extra-high-fast', reasoning_effort: 'high' },
      catalog,
    ).label,
  ).toBe('Grok · High')
  expect(
    sidebarModelDetail(
      {
        provider: 'grok',
        model: 'grok-4.6-thinking-extra-high-fast',
        reasoning_effort: 'unsupported',
      },
      catalog,
    ).label,
  ).toBe('Grok · Extra High')
  const exploded = {
    ...catalog[1]!,
    id: 'grok-4.6-xhigh-fast',
    name: 'Exact',
    reasoning_efforts: [],
  }
  expect(
    sidebarModelDetail({ provider: 'grok', model: exploded.id, reasoning_effort: null }, [
      ...catalog,
      exploded,
    ]).label,
  ).toBe('Exact')
})

test('rows share a provider probe only within the same daemon and provider', async () => {
  const calls: string[] = []
  const client = {
    connected: true,
    async request(command: { type: string }) {
      calls.push(command.type)
      return command.type === 'getSettings'
        ? { type: 'settings', settings: {} }
        : { type: 'providerProbe', probe: { models: [model] } }
    },
  } as unknown as WakuClient
  const one = sidebarProviderModels(client, 'codex')
  const two = sidebarProviderModels(client, 'codex')
  expect(one).toBe(two)
  expect(await one).toEqual([model])
  await sidebarProviderModels(client, 'claude')
  expect(calls).toEqual(['getSettings', 'probeProvider', 'getSettings', 'probeProvider'])
})

test('releasing Option skips queued provider probes', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => {
    release = resolve
  })
  const calls: string[] = []
  const client = {
    connected: true,
    async request(command: { type: string; provider?: string }) {
      calls.push(command.type + (command.provider ?? ''))
      if (command.type === 'getSettings' && calls.length === 1) await gate
      return command.type === 'getSettings'
        ? { type: 'settings', settings: {} }
        : { type: 'providerProbe', probe: { models: [model] } }
    },
  } as unknown as WakuClient
  const first = sidebarProviderModels(client, 'codex')
  let active = true
  const second = sidebarProviderModels(client, 'claude', () => active)
  active = false
  release()
  await first
  await expect(second).rejects.toThrow('cancelled')
  expect(calls).toEqual(['getSettings', 'probeProvidercodex'])
})
