import type {
  ProviderAgentPreset,
  ProviderKind,
  ProviderModel,
  ResponsePayload,
  WakuClient,
} from '@waku/client'
import { providers } from './sidebar-model-detail'
export type Settings = Extract<ResponsePayload, { type: 'settings' }>['settings']
const kinds = Object.keys(providers) as ProviderKind[]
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
    : kinds.filter((kind) => !settings.settings.disabled_providers.includes(kind))
  async function worker() {
    while (client.connected && current()) {
      const provider = remaining.shift()
      if (!provider) return
      try {
        const response = await client.request(
          {
            type: 'probeProvider',
            provider,
            binaryOverride: overrides?.[provider] ?? null,
            discoverModels: true,
            probeVersion: false,
          },
          undefined,
          undefined,
          { timeoutMs: 15000 },
        )
        if (
          current() &&
          client.connected &&
          response.type === 'providerProbe' &&
          response.probe.provider === provider &&
          response.probe.installed
        )
          accept(provider, response.probe.models, response.probe.agent_presets)
      } catch {
        /* One unavailable provider cannot block the rest of the list. */
      }
    }
  }
  await Promise.all([worker(), worker(), worker()])
}
