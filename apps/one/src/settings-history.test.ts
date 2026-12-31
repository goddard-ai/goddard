import { expect, test } from 'bun:test'
import {
  readSettingsPage,
  writeSettingsPage,
  moveSettings,
  removeSettingsPage,
  startSettings,
  visitSettings,
} from './settings-history'

test('settings history restores scroll positions and folds direct revisits', () => {
  const general = startSettings('general')
  const terminal = visitSettings(general, 'terminal', 120)
  const providers = visitSettings(terminal, 'providers', 64)
  const back = moveSettings(providers, 'back', 90)!
  expect(back.current).toEqual({ page: 'terminal', offset: 64 })
  expect(moveSettings(back, 'forward', 75)?.current).toEqual({ page: 'providers', offset: 90 })
  expect(visitSettings(back, 'terminal', 75)).toBe(back)
  const fresh = visitSettings(back, 'general', 80)
  expect(fresh.back).toEqual([{ page: 'terminal', offset: 80 }])
  expect(moveSettings(fresh, 'forward', 0)).toBeNull()
  expect(moveSettings(general, 'back', 0)).toBeNull()
})

test('disabled settings pages disappear from both directions and the current visit', () => {
  const computer = visitSettings(startSettings('daemon'), 'computer', 23)
  const friends = visitSettings(computer, 'friends', 45)
  const back = moveSettings(friends, 'back', 0)!
  expect(removeSettingsPage(back, 'friends').forward).toEqual([])
  expect(removeSettingsPage(friends, 'computer').back).toEqual([{ page: 'daemon', offset: 23 }])
  expect(removeSettingsPage(computer, 'computer')).toEqual(startSettings('daemon'))
})

function pageStorage() {
  const values = new Map<string, string>()
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
    values,
  }
}

test('restore the Settings section separately from search, Add actions and pane history', () => {
  const storage = pageStorage()
  const initial = { page: 'commands' as const, query: 'example', add: true }
  const history = visitSettings(startSettings(initial.page), 'terminal', 450)
  writeSettingsPage(storage, 'local', history.current.page)
  expect([...storage.values.values()]).toEqual(['terminal'])
  expect(readSettingsPage(storage, 'other')).toBeUndefined()
  expect(readSettingsPage(storage, 'local')).toBe('terminal')
  writeSettingsPage(storage, 'local', 'commands')
  expect(readSettingsPage(storage, 'local')).toBe('commands')
  expect([...storage.values.values()]).toEqual(['commands'])
})

test('restore versioned Rust Settings names once and keep an explicit close across launches', () => {
  const storage = pageStorage()
  const legacy = (settings_page: unknown) => () => ({ app_state_version: 1, settings_page })
  expect(readSettingsPage(storage, 'window', legacy('computer_use'))).toBe('computer')
  expect(readSettingsPage(storage, 'window', legacy('memory'))).toBe('general')
  expect(readSettingsPage(storage, 'window', legacy('providers'))).toBe('providers')
  expect(readSettingsPage(storage, 'window', legacy('unknown'))).toBeUndefined()
  expect(
    readSettingsPage(storage, 'window', legacy({ page: 'commands', add: true })),
  ).toBeUndefined()
  expect(
    readSettingsPage(storage, 'window', () => ({
      app_state_version: 2,
      settings_page: 'terminal',
    })),
  ).toBeUndefined()
  writeSettingsPage(storage, 'window', null)
  expect(
    readSettingsPage(storage, 'window', () => {
      throw new Error('unexpected legacy import')
    }),
  ).toBeUndefined()
})

test('a disabled restored section follows the existing Settings fallback and saves the result', () => {
  const storage = pageStorage()
  writeSettingsPage(storage, 'one', 'integrations')
  const history = startSettings(readSettingsPage(storage, 'one')!)
  const gated = removeSettingsPage(history, 'integrations')
  writeSettingsPage(storage, 'one', gated.current.page)
  expect(readSettingsPage(storage, 'one')).toBe('daemon')
})
