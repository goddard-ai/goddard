import { expect, test } from 'bun:test'
import {
  providerHeaders,
  settingJump,
  settingJumpKey,
  cycleSettings,
  settingsPageOrder,
  rankedSettings,
  settingSource,
} from './settings-search'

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

test('a title jump resolves on the full page after ranking changes and runs only once', () => {
  const jumps: string[] = []
  const anchor = (id: string) => ({
    scrollIntoView: (options?: ScrollIntoViewOptions | boolean) =>
      jumps.push(id + ':' + (typeof options === 'object' ? options.block : '')),
  })
  const jump = settingJump('daemon', 'Port')
  jump.bind('daemon', 'Port', anchor('result'))
  jump.bind('daemon', 'Port', null)
  jump.bind('daemon', 'Port', anchor('full'))
  jump.bind('daemon', 'Token', anchor('other row'))
  jump.bind('general', 'Port', anchor('other page'))
  jump.reveal('daemon')
  jump.reveal('daemon')
  expect(jumps).toEqual(['full:start'])
})

test('an unavailable destination never scrolls a fallback page or a detached control', () => {
  const jump = settingJump('computer', 'Screen Recording')
  const anchor = {
    scrollIntoView() {
      throw new Error('stale jump')
    },
  }
  jump.bind('computer', 'Screen Recording', anchor)
  jump.reveal('daemon')
  jump.reveal('computer')
  jump.bind('computer', 'Screen Recording', anchor)
  jump.bind('computer', 'Screen Recording', null)
  jump.reveal('computer')
})

test('only unmodified Enter and Space activate a setting title', () => {
  const event = { key: 'Enter', altKey: false, ctrlKey: false, metaKey: false, shiftKey: false }
  expect(settingJumpKey(event)).toBe(true)
  expect(settingJumpKey({ ...event, key: ' ' })).toBe(true)
  expect(settingJumpKey({ ...event, key: 'ArrowDown' })).toBe(false)
  for (const modifier of ['altKey', 'ctrlKey', 'metaKey', 'shiftKey', 'isComposing']) {
    expect(settingJumpKey({ ...event, [modifier]: true })).toBe(false)
  }
})

test('provider headers match their own descriptions, separately from individual providers', () => {
  expect(providerHeaders('en', 'providers computer', false).coding).toBeTruthy()
  expect(providerHeaders('en', 'providers computer', true).coding).toBeNull()
  expect(providerHeaders('en', 'daemon host', true).coding).toBeTruthy()
  expect(providerHeaders('en', 'hosted credentials', false).inference).toBeTruthy()
  expect(providerHeaders('en', 'cursor-agent', false)).toEqual({ coding: null, inference: null })
  for (const locale of ['en', 'ja', 'zh-CN'] as const) {
    const all = providerHeaders(locale, '', false)
    expect(providerHeaders(locale, all.coding!.title, false).coding).toEqual(all.coding)
    expect(providerHeaders(locale, all.inference!.title, false).inference).toEqual(all.inference)
  }
})
