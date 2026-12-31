import { routingReady } from './auto-route'
import type { routingDefaults, RoutingMode } from './routing-defaults'
import { createContext } from 'react'
import {
  sameSessionRuntimeOptions,
  sessionProviderLocked,
  type AgentSession,
  type ProviderKind,
  type ProviderModel,
  type WakuClient,
} from '@waku/client'
import { providers, sidebarCatalogModel, suffixEffort } from './sidebar-model-detail'
import { shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { shortcutLabel, shortcutSequence, optionLetter } from './shortcut-sequence'
import { effortLocked } from './model-settings'

export type ModelFavorite = {
  provider: ProviderKind
  model: string
  effort?: string | null
  fast?: boolean
}

export type FavoriteSlot = ModelFavorite | 'auto' | null
export const DesktopFavorites = createContext<{
  openJev?: () => void
  routing?: RoutingMode
  defaults?: ReturnType<typeof routingDefaults>
  recent: ModelFavorite[]
  record?: (client: WakuClient, task: AgentSession) => void
  saveSlots?: (slots: FavoriteSlot[]) => void
  slots: FavoriteSlot[]
  windows: Map<string, string | null>
}>({ recent: [], slots: [], windows: new Map() })

function modelEntry(item: unknown): item is { provider: ProviderKind; model: string } {
  if (!item || typeof item !== 'object') return false
  return (
    'provider' in item &&
    typeof item.provider === 'string' &&
    Object.hasOwn(providers, item.provider) &&
    'model' in item &&
    typeof item.model === 'string' &&
    !!item.model.trim()
  )
}

// Never compact malformed entries or renumber slots after the Auto row.
export function favoriteSlots(settings: unknown, limit = 9): FavoriteSlot[] {
  const saved = settings as { favorite_models?: unknown; auto_favorite_position?: unknown } | null
  const slots: FavoriteSlot[] = Array.isArray(saved?.favorite_models)
    ? saved.favorite_models.slice(0, limit).map((item: unknown) => {
        if (!modelEntry(item)) return null
        const { provider, model, effort, fast } = item as ModelFavorite
        if (effort != null && typeof effort !== 'string') return null
        if (fast !== undefined && typeof fast !== 'boolean') return null
        return { provider, model, effort, fast }
      })
    : []
  const auto = saved?.auto_favorite_position
  if (typeof auto === 'number' && Number.isSafeInteger(auto) && auto >= 0 && auto < limit)
    slots.splice(auto, 0, 'auto')
  return slots.slice(0, limit)
}

export function rememberedWindows(state: unknown) {
  const entries = (state as { remembered_model_traits?: unknown } | null)?.remembered_model_traits
  const windows = new Map<string, string | null>()
  if (Array.isArray(entries))
    for (const item of entries) {
      if (
        !modelEntry(item) ||
        !('context_window' in item) ||
        typeof item.context_window !== 'string'
      )
        continue
      windows.set(modelKey(item.provider, item.model), item.context_window)
    }
  return windows
}

export function modelKey(provider: ProviderKind, model: string) {
  return provider + ':' + model
}

export function favoriteKeys(bytes?: ArrayBuffer) {
  const resolve = shortcutResolver(bytes)
  const context = 'ComposerExists && !Terminal'
  const keys = Array.from({ length: 9 }, (_, i) => String(i + 1)).flatMap((action) =>
    resolve('model.favorite.' + action, context, context, ['secondary', 'alt', action]).map(
      (keys) => ({ keys, action }),
    ),
  )
  const sequence = shortcutSequence<string>()
  return {
    hints: new Map(keys.map(({ action, keys }) => [Number(action) - 1, shortcutLabel(keys)])),
    reset: sequence.reset,
    match(event: ShortcutKey & { code?: string; repeat?: boolean; isComposing?: boolean }) {
      const stroke =
        event.altKey && /^Digit[1-9]$/.test(event.code ?? '')
          ? {
              key: event.code!.slice(-1),
              metaKey: event.metaKey,
              altKey: true,
              ctrlKey: event.ctrlKey,
              shiftKey: event.shiftKey,
              repeat: event.repeat,
            }
          : optionLetter(event)
      const result = sequence.match(stroke, !!event.isComposing, keys)
      return result === null || result === 'prefix' ? result : Number(result) - 1
    },
  }
}

export function dispatchFavorite(
  profile: ReturnType<typeof favoriteKeys>,
  event: KeyboardEvent,
  slots: readonly FavoriteSlot[],
  choose: (favorite: ModelFavorite | 'auto') => void,
  options?: { blocked?: () => boolean; dismiss?: () => void },
) {
  if (event.defaultPrevented || event.isComposing || !slots.length) {
    profile.reset()
    return false
  }
  const slot = profile.match(event)
  if (slot === null || (slot !== 'prefix' && !slots[slot])) return false
  if (options?.blocked?.()) {
    profile.reset()
    return false
  }
  event.preventDefault()
  event.stopImmediatePropagation()
  if (slot !== 'prefix') {
    options?.dismiss?.()
    choose(slots[slot]!)
  }
  return true
}

export function normalizeFavorite(
  favorite: ModelFavorite,
  models: readonly ProviderModel[],
  fillDefault = true,
) {
  const { provider } = favorite
  const match = sidebarCatalogModel(models, favorite.model, provider)
  const model = match?.suffix ? match.model.id : favorite.model
  const metadata = models.find((item) => item.id === model)
  const effort =
    favorite.effort ??
    (match?.suffix ? suffixEffort(match.suffix, match.model)?.id : undefined) ??
    (fillDefault
      ? (metadata?.default_reasoning_effort ?? metadata?.reasoning_efforts[0]?.id)
      : null) ??
    null
  const fast =
    favorite.fast ||
    (match?.suffix.split('-').includes('fast') &&
      match.model.service_tiers.some((tier) => tier.id === 'fast'))
  return { provider, model, effort, fast: !!fast }
}

export function favoritePatch(
  task: AgentSession,
  favorite: ModelFavorite,
  models: readonly ProviderModel[],
  windows: ReadonlyMap<string, string | null>,
  fillDefault = true,
) {
  const { provider, model, effort, fast } = normalizeFavorite(favorite, models, fillDefault)
  return {
    provider,
    model,
    reasoning_effort: effort,
    service_tier: fast ? 'fast' : null,
    context_window:
      task.provider === provider && task.model === model
        ? task.context_window
        : (windows.get(modelKey(provider, model)) ?? null),
    agent_preset: provider === task.provider ? task.agent_preset : null,
    auto_route: false,
    route_decision: null,
  }
}

export async function resolveFavorite(
  client: WakuClient,
  task: AgentSession,
  draft: boolean,
  favorite: ModelFavorite,
  windows: ReadonlyMap<string, string | null>,
  current: () => boolean,
  fillDefault = true,
  allowSwitch = false,
) {
  const valid = () => client.connected && current()
  if (!valid() || effortLocked(task.status)) return
  const { provider } = favorite
  const settings = await client.request({ type: 'getSettings' })
  if (!valid()) return
  if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
  const disabled = settings.settings.disabled_providers.includes(provider)
  if (disabled && (draft || task.provider !== provider)) return
  const response = await client.request({
    type: 'probeProvider',
    provider,
    binaryOverride: settings.settings.provider_binary_overrides?.[provider] ?? null,
    discoverModels: true,
    probeVersion: false,
  })
  if (!valid()) return
  if (response.type !== 'providerProbe' || response.probe.provider !== provider)
    throw new Error('Could not load the favorite model.')
  let latest = task
  if (!draft) {
    const result = await client.request({ type: 'hydrateSession', sessionId: task.id })
    if (!valid()) return
    const session = result.type === 'session' && result.session
    if (
      !session ||
      session.id !== task.id ||
      session.project_id !== task.project_id ||
      session.archived_at != null ||
      effortLocked(session.status) ||
      !sameSessionRuntimeOptions(task, session)
    )
      throw new Error('Task settings changed. Try choosing the favorite again.')
    latest = session
  }
  const locked = !draft && sessionProviderLocked(latest)
  const switching = locked && latest.provider !== provider
  if (switching && !allowSwitch)
    throw new Error('Switching providers on a started task requires conversation compaction.')
  if ((!locked || switching) && (disabled || !response.probe.installed)) return
  const patch = favoritePatch(latest, favorite, response.probe.models, windows, fillDefault)
  if (sameSessionRuntimeOptions(latest, { ...latest, ...patch }) && !latest.auto_route) return
  return { latest, patch, switching, missing: !routingReady(settings.settings) }
}
