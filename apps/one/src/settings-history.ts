import type { SettingsPage } from './palette-settings'
import { settingsPageOrder } from './settings-search'

type SettingsStorage = Pick<Storage, 'getItem' | 'setItem'>
const settingsKey = (scope: string) => 'goddard.one.settings-page.v1:' + encodeURIComponent(scope)

// The workspace underneath Settings is restored independently. Only remember
// the section, never a search, scroll history, or an Add action from the palette.
export function readSettingsPage(storage: SettingsStorage, scope: string, legacy?: () => unknown) {
  const saved = storage.getItem(settingsKey(scope))
  if (saved !== null) return settingsPageOrder.find((page) => page === saved)
  const state = legacy?.()
  if (
    !state ||
    typeof state !== 'object' ||
    !('app_state_version' in state) ||
    state.app_state_version !== 1 ||
    !('settings_page' in state)
  )
    return
  const page = state.settings_page
  if (page === 'computer_use') return 'computer'
  if (page === 'memory') return 'general'
  return settingsPageOrder.find((candidate) => candidate === page)
}

export function writeSettingsPage(
  storage: SettingsStorage,
  scope: string,
  page: SettingsPage | null,
) {
  const key = settingsKey(scope)
  // An explicit close must supersede the imported Rust selection on the next launch.
  const value = page ?? ''
  if (storage.getItem(key) !== value) storage.setItem(key, value)
}

type Entry = { page: SettingsPage; offset: number }
export type SettingsHistory = { current: Entry; back: Entry[]; forward: Entry[] }

export function startSettings(page: SettingsPage): SettingsHistory {
  return { current: { page, offset: 0 }, back: [], forward: [] }
}

export function visitSettings(
  history: SettingsHistory,
  page: SettingsPage,
  offset: number,
): SettingsHistory {
  if (history.current.page === page) return history
  const back = history.back.filter((entry) => entry.page !== page)
  back.push({ page: history.current.page, offset })
  return { current: { page, offset: 0 }, back, forward: [] }
}

export function moveSettings(
  history: SettingsHistory,
  direction: 'back' | 'forward',
  offset: number,
) {
  const target = history[direction].at(-1)
  if (!target) return null
  const other = direction === 'back' ? 'forward' : 'back'
  return {
    ...history,
    current: target,
    [direction]: history[direction].slice(0, -1),
    [other]: [...history[other], { page: history.current.page, offset }],
  }
}

export function removeSettingsPage(history: SettingsHistory, page: SettingsPage): SettingsHistory {
  const available = (entry: Entry) => entry.page !== page
  const back = history.back.filter(available)
  const forward = history.forward.filter(available)
  if (history.current.page === page) {
    return {
      current: { page: 'daemon', offset: 0 },
      back: back.filter((entry) => entry.page !== 'daemon'),
      forward: forward.filter((entry) => entry.page !== 'daemon'),
    }
  }
  if (back.length === history.back.length && forward.length === history.forward.length)
    return history
  return { ...history, back, forward }
}
