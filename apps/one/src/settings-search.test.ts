import { expect, test } from 'bun:test'
import { cycleSettings, settingsPageOrder, rankedSettings, settingSource } from './settings-search'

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

test('setting text outranks inherited group and page matches across sections', () => {
  const terms = ['git']
  const rows = rankedSettings([
    { page: 'general', source: settingSource(terms, { label: 'Base' }, 'Git'), body: 'base' },
    {
      page: 'experiments',
      source: settingSource(terms, { label: 'Git panel' }, 'Git'),
      body: 'panel',
    },
    { page: 'terminal', source: settingSource(terms, { label: 'Font' }), body: 'font' },
    {
      page: 'general',
      source: settingSource(terms, { label: 'Fetch', description: 'Git remote' }, 'Git'),
      body: 'fetch',
    },
  ])
  expect(rows.map((row) => row.body)).toEqual(['fetch', 'panel', 'base', 'font'])
  expect(settingSource(['git', 'base'], { label: 'Base' }, 'Git')).toBe('setting')
  const targets = rows.map((row) => row.page + '-' + row.source)
  expect(cycleSettings(targets, 'experiments-setting', 1)).toBe('general-group')
})
