import { expect, test } from 'bun:test'
import { cycleSettings, settingsPageOrder } from './settings-search'

test('settings arrows enter at either end, skip missing pages and wrap within results', () => {
  const matches = settingsPageOrder.filter((page) => ['general', 'terminal', 'jev'].includes(page))
  expect(cycleSettings(matches, undefined, 1)).toBe('general')
  expect(cycleSettings(matches, undefined, -1)).toBe('jev')
  expect(cycleSettings(matches, 'general', 1)).toBe('terminal')
  expect(cycleSettings(matches, 'jev', 1)).toBe('general')
  expect(cycleSettings(matches, 'general', -1)).toBe('jev')
  expect(cycleSettings(matches, 'computer', -1)).toBe('jev')
  expect(cycleSettings([], undefined, 1)).toBeUndefined()
})
