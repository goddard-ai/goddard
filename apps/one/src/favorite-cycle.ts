import type { AgentSession, ProviderKind, ProviderModel } from '@waku/client'
import { requestText, type DesktopLocale } from './desktop-language'
import {
  favoriteSlots,
  normalizeFavorite,
  type ModelFavorite,
  type FavoriteSlot,
} from './model-favorites'
import { modelAndEffort, providers, sidebarCatalogModel } from './sidebar-model-detail'

type Catalog = { models: ProviderModel[]; enabled: boolean }
export type FavoriteOption = {
  kind: 'favorite'
  combo: ReturnType<typeof normalizeFavorite>
  selected: boolean
  label: string
  detail?: string
  subtitle: string
  hint?: string
  recent: boolean
}

export function currentCombo(task: AgentSession, models: readonly ProviderModel[]) {
  const { model, effort } = modelAndEffort(task, models)
  const id = model?.id ?? task.model
  if (!id) return
  const tier = task.service_tier
  const suffix = task.model && sidebarCatalogModel(models, task.model, task.provider)?.suffix
  const fast =
    tier && (tier === 'default' || model?.service_tiers.some((t) => t.id === tier))
      ? tier === 'fast'
      : !!(
          suffix &&
          suffix.split('-').includes('fast') &&
          model?.service_tiers.some((t) => t.id === 'fast')
        ) || model?.default_service_tier === 'fast'
  return {
    provider: task.provider,
    model: id,
    effort:
      effort?.id ??
      (task.provider === 'openCode'
        ? null
        : (model?.default_reasoning_effort ?? model?.reasoning_efforts[0]?.id ?? null)),
    fast,
  }
}

function comboKey({ provider, model, effort, fast }: ModelFavorite) {
  return JSON.stringify([provider, model, effort, fast])
}

export function favoriteCycleOptions(
  locale: DesktopLocale,
  task: AgentSession,
  locked: boolean,
  slots: FavoriteSlot[],
  recent: ModelFavorite[],
  catalogs: ReadonlyMap<ProviderKind, Catalog>,
  hints: ReadonlyMap<number, string>,
) {
  const rows: FavoriteOption[] = []
  const selected = task.auto_route
    ? undefined
    : currentCombo(task, catalogs.get(task.provider)?.models ?? [])
  const seen = new Set<string>()
  function add(item: FavoriteSlot, index?: number) {
    if (!item || item === 'auto') return false
    const provider = item.provider
    const catalog = catalogs.get(provider)
    if (locked ? provider !== task.provider : !catalog?.enabled) return false
    const combo = normalizeFavorite(item, catalog?.models ?? [], index !== undefined)
    const key = comboKey(combo)
    if (seen.has(key)) return false
    seen.add(key)
    const model = catalog?.models.find((m) => m.id === combo.model)
    const name = providers[provider].name
    const sub = model?.sub_provider?.trim()
    rows.push({
      kind: 'favorite',
      combo,
      selected: !!selected && key === comboKey(selected),
      label: model ? requestText(locale, model.name_i18n ?? undefined, model.name) : combo.model,
      detail:
        model?.reasoning_efforts.find((e) => e.id === combo.effort)?.label ??
        combo.effort ??
        undefined,
      subtitle: sub && sub.toLowerCase() !== name.toLowerCase() ? sub + ' · ' + name : name,
      hint: index === undefined ? undefined : hints.get(index),
      recent: index === undefined,
    })
    return true
  }
  slots.forEach((slot, index) => add(slot, index))
  recent.some((item) => add(item))
  return rows
}

export function recentModels(...sources: unknown[]) {
  const result: ModelFavorite[] = []
  const seen = new Set<string>()
  for (const source of sources) {
    for (const entry of favoriteSlots({ favorite_models: source }, Infinity)) {
      if (!entry || entry === 'auto') continue
      const key = JSON.stringify([entry.provider, entry.model, entry.effort])
      if (seen.has(key)) continue
      seen.add(key)
      result.push(entry)
      if (result.length === 32) return result
    }
  }
  return result
}
