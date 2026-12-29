import { expect, test } from 'bun:test'
import { moveSettings, removeSettingsPage, startSettings, visitSettings } from './settings-history'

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
