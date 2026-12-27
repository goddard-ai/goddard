import { proxy } from 'onyxia/valtio'
import { desktopText, type DesktopLocale } from './desktop-language'

export const actions = [
  ['run-tests', 'suggestions.run_tests', 'suggestions.action_run_tests'],
  ['fix-bug', 'suggestions.fix_bug', 'suggestions.action_fix_bug'],
  ['fix-errors', 'suggestions.fix_errors', 'suggestions.action_fix_errors'],
  ['commit-changes', 'suggestions.commit_changes', 'suggestions.action_commit_changes'],
  ['add-tests', 'suggestions.add_tests', 'suggestions.action_add_tests'],
  ['review-changes', 'suggestions.review_changes', 'suggestions.action_review_changes'],
  ['open-pr', 'suggestions.open_pr', 'suggestions.action_open_pr'],
  ['you-decide', 'suggestions.you_decide', 'suggestions.action_you_decide'],
  ['implement-plan', 'suggestions.implement_plan', 'suggestions.action_implement_plan'],
  ['diagnose', 'suggestions.diagnose', 'suggestions.action_diagnose'],
  ['whats-next', 'suggestions.whats_next', 'suggestions.action_whats_next'],
  ['address-review', 'suggestions.address_review', 'suggestions.action_address_review'],
  ['fix-ci', 'suggestions.fix_ci', 'suggestions.action_fix_ci'],
  ['commit', 'suggestions.commit', 'suggestions.action_commit'],
  ['push', 'suggestions.push', 'suggestions.action_push'],
  ['sync', 'suggestions.sync', 'suggestions.action_sync'],
  ['land', 'suggestions.land', 'suggestions.action_land'],
] as const

type StorageLike = Pick<Storage, 'getItem' | 'setItem'> | null
type Action = (typeof actions)[number][0]
export const automaticActions = [
  'do-that',
  'run-tests',
  'fix-errors',
  'commit-changes',
  'add-tests',
  'review-changes',
  'open-pr',
  'you-decide',
  'implement-plan',
  'diagnose',
  'whats-next',
  'address-review',
  'fix-ci',
  'push',
  'land',
] as const
export type AutomaticAction = (typeof automaticActions)[number]
type Thresholds = Partial<Record<AutomaticAction, number>>
function thresholds(raw: unknown) {
  const result: Thresholds = {}
  if (raw && typeof raw === 'object')
    for (const id of automaticActions) {
      const value = (raw as Record<string, unknown>)[id]
      if (typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= 255)
        result[id] = Math.min(100, Math.max(80, value))
    }
  return result
}
export function automaticAllowed(
  choices: { enabled: boolean; disabled: readonly string[]; automatic: Thresholds },
  action: string,
  probability: number,
) {
  const id = automaticActions.find((id) => id === action)
  const threshold = id && choices.automatic[id]
  return (
    choices.enabled &&
    !choices.disabled.includes(action) &&
    threshold !== undefined &&
    threshold >= 80 &&
    threshold <= 100 &&
    Number.isFinite(probability) &&
    probability <= 1 &&
    probability >= threshold / 100
  )
}
export function importedSuggestions(settings: {
  move_fast_break_things?: unknown
  automatic_suggested_actions?: unknown
  status_markers_enabled?: unknown
  action_predictions_enabled?: unknown
  disabled_suggested_actions?: unknown
}) {
  return {
    automatic: thresholds(settings.automatic_suggested_actions),
    fast: settings.move_fast_break_things === true,
    markers: settings.status_markers_enabled !== false,
    enabled: settings.action_predictions_enabled !== false,
    disabled: Array.isArray(settings.disabled_suggested_actions)
      ? settings.disabled_suggested_actions.filter((id): id is string => typeof id === 'string')
      : [],
  }
}
export function createSuggestions() {
  const state = proxy({
    automatic: {} as Thresholds,
    fast: false,
    markers: false,
    enabled: false,
    disabled: [] as string[],
  })
  let key = ''
  function restore(
    profile: string,
    defaults: ReturnType<typeof importedSuggestions>,
    storage: StorageLike,
  ) {
    key = 'one.suggestions.' + profile
    Object.assign(state, defaults)
    try {
      const value = JSON.parse(storage?.getItem(key) ?? 'null')
      if (
        typeof value?.enabled === 'boolean' &&
        Array.isArray(value.disabled) &&
        value.disabled.every((id: unknown) => typeof id === 'string')
      )
        Object.assign(state, {
          automatic:
            value.automatic === undefined ? defaults.automatic : thresholds(value.automatic),
          fast: typeof value.fast === 'boolean' ? value.fast : defaults.fast,
          markers: typeof value.markers === 'boolean' ? value.markers : defaults.markers,
          enabled: value.enabled,
          disabled: value.disabled,
        })
    } catch {}
  }
  function persist(storage: StorageLike, patch: Partial<ReturnType<typeof importedSuggestions>>) {
    if (!storage || !key) return false
    try {
      storage.setItem(key, JSON.stringify({ ...state, ...patch }))
    } catch {
      return false
    }
    Object.assign(state, patch)
    return true
  }
  function toggle(storage: StorageLike, action?: Action | 'fast' | 'markers') {
    if (!action) return persist(storage, { enabled: !state.enabled })
    if (action === 'markers') return persist(storage, { markers: !state.markers })
    if (action === 'fast') return persist(storage, { fast: !state.fast })
    return persist(storage, {
      disabled: state.disabled.includes(action)
        ? state.disabled.filter((id) => id !== action)
        : [...state.disabled, action],
    })
  }
  function setAutomatic(storage: StorageLike, id: AutomaticAction, value: number | null) {
    const automatic = { ...state.automatic }
    if (value === null) delete automatic[id]
    else if (Number.isInteger(value)) automatic[id] = Math.max(80, Math.min(100, value))
    else return false
    return persist(storage, { automatic })
  }
  return { state, restore, toggle, setAutomatic }
}
export const suggestions = createSuggestions()
export function suggestionRows(locale: DesktopLocale, disabled: readonly string[]) {
  return actions.map(([id, label, key]) => {
    const enabled = !disabled.includes(id)
    const description = desktopText(locale, key)
    return {
      id,
      enabled,
      title: desktopText(locale, label),
      description: enabled
        ? description
        : desktopText(locale, 'suggestions.action_disabled', { description }),
    }
  })
}

export function actionEnabled(
  choices: { enabled: boolean; disabled: readonly string[] },
  id: Action,
) {
  return choices.enabled && !choices.disabled.includes(id)
}
