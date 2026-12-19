import type { AgentSession, ProviderKind, ProviderModel, WakuClient } from '@waku/client'
import type { providerMarks } from './provider-marks'

const providers: Record<ProviderKind, { name: string; icon: keyof typeof providerMarks }> = {
  antigravity: { name: 'Antigravity', icon: 'antigravity' },
  amp: { name: 'Amp', icon: 'amp' },
  claude: { name: 'Claude', icon: 'claude' },
  codex: { name: 'Codex', icon: 'openai' },
  copilot: { name: 'Copilot', icon: 'copilot' },
  cursor: { name: 'Cursor', icon: 'cursor' },
  deepSeek: { name: 'DeepSeek', icon: 'deepseek' },
  devin: { name: 'Devin', icon: 'devin' },
  droid: { name: 'Droid', icon: 'droid' },
  fx: { name: 'Fx', icon: 'fx' },
  openCode: { name: 'OpenCode', icon: 'opencode' },
  goose: { name: 'Goose', icon: 'goose' },
  grok: { name: 'Grok', icon: 'grok' },
  kimi: { name: 'Kimi', icon: 'kimi' },
  muse: { name: 'Muse', icon: 'muse' },
  ohMyPi: { name: 'Oh My Pi', icon: 'ohmypi' },
  pi: { name: 'Pi', icon: 'pi' },
}

export function sidebarModelDetail(
  task: Pick<AgentSession, 'provider' | 'model' | 'reasoning_effort'>,
  models: readonly ProviderModel[],
) {
  const model = task.model
    ? models.find((item) => item.id === task.model)
    : (models.find((item) => item.is_default) ?? models[0])
  const label = model?.name ?? task.model ?? providers[task.provider].name
  const effort =
    task.reasoning_effort &&
    model?.reasoning_efforts.find((item) => item.id === task.reasoning_effort)
  return {
    label: effort ? `${label} · ${effort.label}` : label,
    icon: providers[task.provider].icon,
  }
}

const caches = new WeakMap<
  WakuClient,
  Map<
    ProviderKind,
    {
      expires: number
      promise: Promise<ProviderModel[]>
      interests: Set<() => boolean>
      pending: boolean
    }
  >
>()
const queues = new WeakMap<WakuClient, Promise<void>>()

/** Share bounded probes between visible rows on the same daemon. */
export function sidebarProviderModels(
  client: WakuClient,
  provider: ProviderKind,
  interested: () => boolean = () => true,
) {
  let cache = caches.get(client)
  if (!cache) caches.set(client, (cache = new Map()))
  const existing = cache.get(provider)
  if (existing && (existing.pending || existing.expires > Date.now())) {
    if (existing.pending) existing.interests.add(interested)
    return existing.promise
  }
  const interests = new Set([interested])
  const wanted = () => [...interests].some((current) => current())
  const previous = queues.get(client) ?? Promise.resolve()
  const promise = previous.then(async () => {
    if (!wanted() || !client.connected) throw new Error('Provider lookup cancelled.')
    const settings = await client.request({ type: 'getSettings' }, undefined, undefined, {
      timeoutMs: 8000,
    })
    if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
    if (!wanted() || !client.connected) throw new Error('Provider lookup cancelled.')
    const response = await client.request(
      {
        type: 'probeProvider',
        provider,
        binaryOverride: settings.settings.provider_binary_overrides?.[provider] ?? null,
        discoverModels: true,
        probeVersion: false,
      },
      undefined,
      undefined,
      { timeoutMs: 8000 },
    )
    if (response.type !== 'providerProbe') throw new Error('Could not load provider models.')
    return response.probe.models
  })
  const entry = { expires: Date.now() + 120_000, promise, interests, pending: true }
  cache.set(provider, entry)
  const tail = promise.then(
    () => {
      entry.pending = false
      entry.expires = Date.now() + 120_000
      interests.clear()
    },
    () => {
      entry.pending = false
      interests.clear()
      if (cache?.get(provider) === entry) cache.delete(provider)
    },
  )
  queues.set(client, tail)
  void tail.then(() => {
    if (queues.get(client) === tail) queues.delete(client)
  })
  return promise
}
