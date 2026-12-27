import { rememberedModelTraits, type ComposerPreferences } from '@waku/client'
import type {
  AgentSession,
  ProviderAgentPreset,
  ProviderKind,
  ProviderModel,
  WakuClient,
} from '@waku/client'
import { discoverPickerModels, type Settings } from './model-discovery'
import { supportsRouteEnvironment } from './execution-environment'
import { providers } from './sidebar-model-detail'
import { agentPresetForSession } from './agent-presets'

export function routingReady(settings: Settings) {
  const provider = settings.eval?.provider
  if (!provider || provider === 'openRouter') return false
  const entry = settings.inference?.[provider]
  return (
    !!entry?.credentialConfigured &&
    (provider !== 'cloudflare' || !!entry.config?.account_id?.trim())
  )
}

export async function autoCatalog(client: WakuClient, task: AgentSession, current: () => boolean) {
  const available = new Map<
    ProviderKind,
    { models: ProviderModel[]; presets: ProviderAgentPreset[] }
  >()
  await discoverPickerModels(
    client,
    undefined,
    current,
    (kind, models, presets) => {
      if (supportsRouteEnvironment(task, kind)) available.set(kind, { models, presets })
    },
    (settings) => {
      if (!routingReady(settings))
        throw new Error('Automatic model routing is unavailable on this daemon.')
    },
  )
  return available
}

type Decision = NonNullable<AgentSession['route_decision']>

// Resolve before creating the first turn. Retries of that turn reuse the prepared task.
export async function routeDraft(
  client: WakuClient,
  draft: AgentSession,
  prompt: string,
  project: string,
  check: () => void,
  preferences?: ComposerPreferences,
): Promise<AgentSession> {
  if (
    !draft.auto_route ||
    draft.provider_cursor ||
    draft.turns.some((turn) => turn.provider_turn_started)
  )
    return draft
  check()
  const lastUsed = { provider: draft.provider, model: draft.model, effort: draft.reasoning_effort }
  function fallback(reason: string): AgentSession {
    return { ...draft, auto_route: false, route_decision: { target: lastUsed, reason } }
  }
  let decision: Decision
  let catalog: Awaited<ReturnType<typeof autoCatalog>>
  try {
    catalog = await autoCatalog(client, draft, () => {
      try {
        check()
        return true
      } catch {
        return false
      }
    })
    check()
    const candidates = (Object.keys(providers) as ProviderKind[]).flatMap((provider) => {
      const entry = catalog.get(provider)
      return entry ? [{ provider, models: entry.models.map((model) => model.id) }] : []
    })
    if (!candidates.length) return fallback('routed-provider-unavailable')
    const response = await client.request(
      { type: 'routeTask', prompt, project, candidates, lastUsed },
      draft.id,
    )
    check()
    if (response.type !== 'routeDecision' || !response.decision?.target)
      return fallback('route-response-failed')
    decision = response.decision
  } catch {
    check()
    return fallback('route-response-failed')
  }
  const { provider, model, effort } = decision.target
  const entry = catalog.get(provider)
  if (!entry) return fallback('routed-provider-unavailable')
  const selected =
    model ?? (entry.models.find((item) => item.is_default) ?? entry.models[0])?.id ?? null
  const same = provider === draft.provider && selected === draft.model
  const remembered =
    preferences && selected ? rememberedModelTraits(preferences, provider, selected) : undefined
  const reasoning =
    effort ?? (same ? draft.reasoning_effort : (remembered?.reasoningEffort ?? null))
  const next = {
    ...draft,
    provider,
    model: selected,
    reasoning_effort: reasoning,
    service_tier: same ? draft.service_tier : (remembered?.serviceTier ?? null),
    context_window: same ? draft.context_window : (remembered?.contextWindow ?? null),
    agent_preset: provider === draft.provider ? draft.agent_preset : null,
    auto_route: false,
    route_decision: { ...decision, target: { provider, model: selected, effort: reasoning } },
  }
  return { ...next, agent_preset: agentPresetForSession(next, entry.presets) }
}
