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
export function importedSuggestions(settings: {
  move_fast_break_things?: unknown
  action_predictions_enabled?: unknown
  disabled_suggested_actions?: unknown
}) {
  return {
    fast: settings.move_fast_break_things === true,
    enabled: settings.action_predictions_enabled !== false,
    disabled: Array.isArray(settings.disabled_suggested_actions)
      ? settings.disabled_suggested_actions.filter((id): id is string => typeof id === 'string')
      : [],
  }
}
export function createSuggestions() {
  const state = proxy({ fast: false, enabled: false, disabled: [] as string[] })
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
          fast: typeof value.fast === 'boolean' ? value.fast : defaults.fast,
          enabled: value.enabled,
          disabled: value.disabled,
        })
    } catch {}
  }
  function toggle(storage: StorageLike, action?: Action | 'fast') {
    if (!storage || !key) return false
    const next = {
      fast: action === 'fast' ? !state.fast : state.fast,
      ...(action === 'fast'
        ? { enabled: state.enabled, disabled: state.disabled }
        : action
          ? {
              enabled: state.enabled,
              disabled: state.disabled.includes(action)
                ? state.disabled.filter((id) => id !== action)
                : [...state.disabled, action],
            }
          : { enabled: !state.enabled, disabled: state.disabled }),
    }
    try {
      storage.setItem(key, JSON.stringify(next))
    } catch {
      return false
    }
    Object.assign(state, next)
    return true
  }
  return { state, restore, toggle }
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
