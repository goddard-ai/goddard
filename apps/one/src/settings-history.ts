import type { SettingsPage } from './palette-settings'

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
