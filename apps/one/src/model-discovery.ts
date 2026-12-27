import type {
  ProviderAgentPreset,
  ProviderKind,
  ProviderModel,
  ResponsePayload,
  WakuClient,
} from '@waku/client'
import { providers } from './sidebar-model-detail'
export type Settings = Extract<ResponsePayload, { type: 'settings' }>['settings']
export const providerKinds = Object.keys(providers) as ProviderKind[]
export async function discoverPickerModels(
  client: WakuClient,
  locked: ProviderKind | undefined,
  current: () => boolean,
  accept: (provider: ProviderKind, models: ProviderModel[], presets: ProviderAgentPreset[]) => void,
  inspect?: (settings: Settings) => void,
) {
  const settings = await client.request({ type: 'getSettings' })
  if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
  if (!current() || !client.connected) return
  inspect?.(settings.settings)
  const overrides = settings.settings.provider_binary_overrides
  const remaining = locked
    ? [locked]
    : providerKinds.filter((kind) => !settings.settings.disabled_providers.includes(kind))
  await probeProviders(client, remaining, overrides, false, current, (provider, result) => {
    if (result?.probe.installed) accept(provider, result.probe.models, result.probe.agent_presets)
  })
}

export type ProbeResult = Extract<ResponsePayload, { type: 'providerProbe' }>
export async function probeProviders(
  client: WakuClient,
  kinds: readonly ProviderKind[],
  overrides: Settings['provider_binary_overrides'],
  probeVersion: boolean,
  current: () => boolean,
  accept: (provider: ProviderKind, result: ProbeResult | null) => void,
) {
  const remaining = [...kinds]
  async function worker() {
    while (client.connected && current()) {
      const provider = remaining.shift()
      if (!provider) return
      let result: ProbeResult | null = null
      try {
        const response = await client.request(
          {
            type: 'probeProvider',
            provider,
            binaryOverride: overrides?.[provider] ?? null,
            discoverModels: true,
            probeVersion,
          },
          undefined,
          undefined,
          { timeoutMs: 15000 },
        )
        if (response.type === 'providerProbe' && response.probe.provider === provider)
          result = response
      } catch {
        /* One unavailable provider cannot block the rest of the list. */
      }
      if (current() && client.connected) accept(provider, result)
    }
  }
  await Promise.all([worker(), worker(), worker()])
}
