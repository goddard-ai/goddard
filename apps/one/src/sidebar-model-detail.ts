import type { AgentSession, ProviderKind, ProviderModel, WakuClient } from '@waku/client'
import type { providerMarks } from './provider-marks'

export const providers: Record<ProviderKind, { name: string; icon: keyof typeof providerMarks }> = {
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

/** Mirror the daemon's packed model matching, including Cursor's CLI aliases. */
export function sidebarCatalogModel(
  models: readonly ProviderModel[],
  requested: string,
  provider: ProviderKind,
) {
  const aliases = [requested]
  if (provider === 'cursor') {
    if (requested.startsWith('cursor-')) aliases.push(requested.slice(7))
    if (requested === 'auto') aliases.push('default')
    else if (requested === 'default') aliases.push('auto')
    const match = /^claude-([^-]+)-(haiku|opus|sonnet)(?:-(.+))?$/.exec(requested)
    if (match) {
      const alias = `claude-${match[2]}-${match[1]!.replaceAll('.', '-')}${match[3] ? '-' + match[3] : ''}`
      if (!aliases.includes(alias)) aliases.push(alias)
    }
  }
  for (const alias of aliases) {
    const model = models.find((item) => item.id === alias)
    if (model) return { model, suffix: '' }
  }
  let best: { model: ProviderModel; suffix: string } | undefined
  for (const alias of aliases)
    for (const model of models) {
      if (alias.startsWith(model.id + '-') && (!best || model.id.length >= best.model.id.length))
        best = { model, suffix: alias.slice(model.id.length + 1) }
    }
  return best
}

export function suffixEffort(suffix: string, model: ProviderModel) {
  const parts = suffix.split('-')
  const extraHigh = suffix.includes('extra-high') || parts.includes('xhigh')
  if (extraHigh) {
    const option = model.reasoning_efforts.find((item) => item.id === 'xhigh')
    if (option) return option
  }
  return model.reasoning_efforts.find((item) => parts.includes(item.id))
}

export function modelAndEffort(
  task: Pick<AgentSession, 'provider' | 'model' | 'reasoning_effort'>,
  models: readonly ProviderModel[],
) {
  const packed = task.model ? sidebarCatalogModel(models, task.model, task.provider) : undefined
  const model = task.model ? packed?.model : (models.find((item) => item.is_default) ?? models[0])
  const explicitEffort =
    task.reasoning_effort &&
    model?.reasoning_efforts.find((item) => item.id === task.reasoning_effort)
  const effort =
    explicitEffort || (model && packed?.suffix ? suffixEffort(packed.suffix, model) : undefined)
  return { model, effort }
}

export function selectedTier(
  task: Pick<AgentSession, 'provider' | 'model' | 'service_tier'>,
  model: ProviderModel,
) {
  const explicit = task.service_tier
  if (
    explicit &&
    (explicit === 'default' || model.service_tiers.some((tier) => tier.id === explicit))
  )
    return explicit
  const suffix = task.model && sidebarCatalogModel([model], task.model, task.provider)?.suffix
  if (
    suffix &&
    suffix.split('-').includes('fast') &&
    model.service_tiers.some((tier) => tier.id === 'fast')
  )
    return 'fast'
  return model.default_service_tier ?? 'default'
}

export function sidebarModelDetail(
  task: Pick<AgentSession, 'provider' | 'model' | 'reasoning_effort'>,
  models: readonly ProviderModel[],
) {
  const { model, effort } = modelAndEffort(task, models)
  const label = model?.name ?? task.model ?? providers[task.provider].name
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
      enabled: boolean
      pending: boolean
    }
  >
>()
const queues = new WeakMap<WakuClient, Promise<void>>()

/** Share bounded probes between visible rows on the same daemon. */
function lookupProvider(
  client: WakuClient,
  provider: ProviderKind,
  interested: () => boolean = () => true,
) {
  let cache = caches.get(client)
  if (!cache) caches.set(client, (cache = new Map()))
  const existing = cache.get(provider)
  if (existing && (existing.pending || existing.expires > Date.now())) {
    if (existing.pending) existing.interests.add(interested)
    return existing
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
    entry.enabled =
      !!response.probe.installed && !settings.settings.disabled_providers?.includes(provider)
    return response.probe.models
  })
  const entry = { expires: Date.now() + 120_000, promise, interests, pending: true, enabled: false }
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
  return entry
}

export function sidebarProviderModels(
  client: WakuClient,
  provider: ProviderKind,
  interested?: () => boolean,
) {
  return lookupProvider(client, provider, interested).promise
}

export async function favoriteCatalog(
  client: WakuClient,
  provider: ProviderKind,
  interested: () => boolean,
) {
  const entry = lookupProvider(client, provider, interested)
  const models = await entry.promise
  return { models, enabled: entry.enabled }
}
