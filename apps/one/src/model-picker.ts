import type { AgentSession, ProviderKind, ProviderModel, WakuClient } from '@waku/client'
import { desktopText, requestText, type DesktopLocale } from './desktop-language'
import { modelAndEffort, providers } from './sidebar-model-detail'
import {
  favoriteSlots,
  normalizeFavorite,
  type FavoriteSlot,
  type ModelFavorite,
} from './model-favorites'
import { currentCombo } from './favorite-cycle'
import { resolveShortcut } from './composer-shortcuts'
import { shortcutSequence, shortcutLabel } from './shortcut-sequence'

export type PickerCatalog = ReadonlyMap<ProviderKind, ProviderModel[]>
export type ModelRow = {
  key: string
  combo: ModelFavorite
  label: string
  detail?: string
  subtitle: string
  search: string
  selected: boolean
  favorite?: number
  recent?: number
  section: ProviderKind | 'favorites' | 'recent'
}

const kinds = Object.keys(providers) as ProviderKind[]
export function modelLabel(locale: DesktopLocale, task: AgentSession, models: ProviderModel[]) {
  const pending =
    task.auto_route &&
    !task.provider_cursor &&
    !task.turns.some((turn) => turn.provider_turn_started)
  if (pending) return { auto: true, label: desktopText(locale, 'models.auto') }
  const { model } = modelAndEffort(task, models)
  const label = model
    ? requestText(locale, model.name_i18n ?? undefined, model.name)
    : (task.model ?? providers[task.provider].name)
  const reason = task.route_decision?.reason
  const fallback = reason === 'route-response-failed' || reason === 'routed-provider-unavailable'
  return {
    auto: false,
    label: reason
      ? desktopText(locale, fallback ? 'models.auto_fallback' : 'models.auto_routed', {
          model: label,
        })
      : label,
  }
}

export function comboId(combo: ModelFavorite) {
  return JSON.stringify([combo.provider, combo.model, combo.effort ?? null, !!combo.fast])
}
export function readPickerFavorites(raw: string | null, original: FavoriteSlot[]) {
  try {
    const value = JSON.parse(raw ?? 'null')
    if (!Array.isArray(value)) return original
    const slots = favoriteSlots({ favorite_models: value }, Infinity)
    for (const [index, item] of value.entries()) {
      if (item === 'auto') slots[index] = 'auto'
      else if (item !== null && !slots[index]) return original
    }
    return slots
  } catch {
    return original
  }
}

export function togglePickerFavorite(
  slots: FavoriteSlot[],
  combo: ModelFavorite,
  catalog: PickerCatalog,
) {
  const remaining = slots.filter(
    (item) =>
      !item ||
      item === 'auto' ||
      item.provider !== combo.provider ||
      comboId(normalizeFavorite(item, catalog.get(item.provider) ?? [])) !== comboId(combo),
  )
  return remaining.length === slots.length ? [...slots, combo] : remaining
}

// Shortcut slots include Auto and providers hidden by the current filter.
export function movePickerFavorite(slots: FavoriteSlot[], from: number, to: number) {
  if (from === to || !Number.isInteger(from) || !Number.isInteger(to) || !slots[from] || !slots[to])
    return slots
  const next = slots.slice()
  next.splice(from, 1)
  next.splice(to, 0, slots[from]!)
  return next
}

export function modelRows(
  locale: DesktopLocale,
  task: AgentSession,
  catalog: PickerCatalog,
  slots: FavoriteSlot[],
  recent: ModelFavorite[],
  parked: ReadonlyMap<string, { combo: ModelFavorite; index: number }> = new Map(),
) {
  const favorites = new Map<string, number>()
  const recents = new Map<string, number>()
  const rows = new Map<string, ModelRow>()
  const current = currentCombo(task, catalog.get(task.provider) ?? [])
  const selected =
    current && !modelLabel(locale, task, catalog.get(task.provider) ?? []).auto
      ? comboId(current)
      : undefined
  const add = (combo: ModelFavorite, model?: ProviderModel) => {
    const key = comboId(combo)
    if (rows.has(key)) return
    const provider = providers[combo.provider].name
    const sub = model?.sub_provider?.trim()
    const effort = model?.reasoning_efforts.find((e) => e.id === combo.effort)
    const label = model
      ? requestText(locale, model.name_i18n ?? undefined, model.name)
      : combo.model
    const favorite = favorites.get(key)
    const rank = recents.get(key)
    rows.set(key, {
      key,
      combo,
      label,
      detail: effort
        ? requestText(locale, effort.label_i18n ?? undefined, effort.label)
        : (combo.effort ?? undefined),
      subtitle:
        sub && sub.toLowerCase() !== provider.toLowerCase() ? sub + ' · ' + provider : provider,
      search: [
        label,
        model?.name,
        combo.model,
        provider,
        sub,
        combo.effort,
        combo.fast ? 'fast' : '',
      ]
        .join(' ')
        .toLowerCase(),
      selected: key === selected,
      favorite,
      recent: rank,
      section:
        favorite !== undefined || parked.has(key)
          ? 'favorites'
          : rank !== undefined
            ? 'recent'
            : combo.provider,
    })
  }
  const stored: ModelFavorite[] = []
  slots.forEach((slot, index) => {
    if (!slot || slot === 'auto' || !catalog.has(slot.provider)) return
    const combo = normalizeFavorite(slot, catalog.get(slot.provider)!)
    const key = comboId(combo)
    if (!favorites.has(key)) favorites.set(key, index)
    stored.push(combo)
  })
  recent.forEach((item, index) => {
    const key = comboId(normalizeFavorite(item, catalog.get(item.provider) ?? [], false))
    if (!recents.has(key)) recents.set(key, index)
  })
  for (const provider of kinds) {
    const models = catalog.get(provider)
    if (!models) continue
    for (const model of [...models].sort((a, b) =>
      a.name.toLowerCase().localeCompare(b.name.toLowerCase()),
    )) {
      const efforts = model.reasoning_efforts.length
        ? model.reasoning_efforts.map((row) => row.id)
        : [null]
      const fast = model.service_tiers.some((row) => row.id === 'fast')
      for (const effort of efforts) {
        add({ provider, model: model.id, effort, fast: false }, model)
        if (fast) add({ provider, model: model.id, effort, fast: true }, model)
      }
    }
  }
  for (const combo of [...stored, ...Array.from(parked.values(), (item) => item.combo)]) {
    const models = catalog.get(combo.provider)
    if (models)
      add(
        combo,
        models.find((item) => item.id === combo.model),
      )
  }
  const result = [...rows.values()].sort(
    (a, b) =>
      (a.favorite ?? Infinity) - (b.favorite ?? Infinity) ||
      (a.recent ?? Infinity) - (b.recent ?? Infinity),
  )
  for (const [key, item] of [...parked].sort((a, b) => a[1].index - b[1].index)) {
    const row = rows.get(key)
    if (!row || row.favorite !== undefined) continue
    result.splice(result.indexOf(row), 1)
    result.splice(item.index, 0, row)
  }
  return result
}

export function filterModels(rows: ModelRow[], query: string) {
  const tokens = query.toLowerCase().trim().split(/\s+/)
  return rows.filter((row) =>
    tokens.every((token) =>
      token.startsWith('provider:')
        ? row.combo.provider.toLowerCase() === token.slice(9)
        : token.startsWith('effort:')
          ? row.combo.effort?.toLowerCase() === token.slice(7)
          : row.search.includes(token),
    ),
  )
}

export function providerQuery(query: string, provider: ProviderKind) {
  const token = 'provider:' + provider.toLowerCase()
  const words = query.trim().split(/\s+/).filter(Boolean)
  let inserted = words.some((word) => word.toLowerCase() === token)
  const result = words.flatMap((word) => {
    if (!word.toLowerCase().startsWith('provider:')) return [word]
    if (inserted) return []
    inserted = true
    return [token]
  })
  if (!inserted) result.push(token)
  return result.join(' ')
}

export async function discoverPickerModels(
  client: WakuClient,
  locked: ProviderKind | undefined,
  current: () => boolean,
  accept: (provider: ProviderKind, models: ProviderModel[]) => void,
) {
  const settings = await client.request({ type: 'getSettings' })
  if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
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
          accept(provider, response.probe.models)
      } catch {
        /* One unavailable provider cannot block the rest of the list. */
      }
    }
  }
  await Promise.all([worker(), worker(), worker()])
}

export function modelPickerKeys(bytes?: ArrayBuffer) {
  const forward = resolveShortcut(bytes, 'workspace.toggle_model_picker', '', '', [
    'secondary',
    '/',
  ])
  const backward = resolveShortcut(bytes, 'workspace.step_model_picker_backward', '', '', [
    'secondary',
    'shift',
    '/',
  ])
  const bindings = [
    ...forward.map((keys) => ({ keys, action: 'forward' as const })),
    ...backward.map((keys) => ({ keys, action: 'backward' as const })),
  ]
  const sequence = shortcutSequence<'forward' | 'backward'>()
  return {
    hint: forward.length ? shortcutLabel(forward[forward.length - 1]!) : undefined,
    reset: sequence.reset,
    match(event: KeyboardEvent) {
      const stroke =
        event.code === 'Slash'
          ? {
              key: '/',
              metaKey: event.metaKey,
              shiftKey: event.shiftKey,
              altKey: event.altKey,
              ctrlKey: event.ctrlKey,
              repeat: event.repeat,
            }
          : event
      return sequence.match(stroke, event.isComposing, bindings)
    },
  }
}
