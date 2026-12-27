import { expect, test } from 'bun:test'
import { openPanelTab, closePanelTab, labelPanelTab, type PanelTabs } from './panel-tabs'
import { browserAddress, searchUrl } from './browser-tabs'

test('browser addresses distinguish local servers, domains, and search terms', () => {
  expect(browserAddress(' localhost:3000/api ')).toBe('http://localhost:3000/api')
  expect(browserAddress('127.0.0.1:5173')).toBe('http://127.0.0.1:5173/')
  expect(browserAddress('[::1]:3001')).toBe('http://[::1]:3001/')
  expect(browserAddress('example.com/docs?q=1')).toBe('https://example.com/docs?q=1')
  expect(browserAddress('http://example.com')).toBe('http://example.com/')
  expect(browserAddress('rust borrow checker')).toBe(
    'https://www.google.com/search?q=rust+borrow+checker',
  )
  expect(browserAddress('a&b=c')).toBe('https://www.google.com/search?q=a%26b%3Dc')
  expect(browserAddress('日本語')).toBe(
    'https://www.google.com/search?q=%E6%97%A5%E6%9C%AC%E8%AA%9E',
  )
})

test('browser address entry rejects malformed and non-web targets', () => {
  for (const input of [
    '',
    'file:///private/file',
    'javascript:alert(1)',
    'data:text/html,hi',
    'https://name:pass@localhost',
    'localhost:70000',
    'https://',
  ]) {
    expect(browserAddress(input)).toBeUndefined()
  }
})

test('new tabs preserve the previous task and select an adjacent sibling on close', () => {
  const a = { kind: 'browser' as const, scope: 'task:one', id: 'a', url: 'http://localhost:4000/' }
  const b = { ...a, id: 'b' }
  const c = { ...a, id: 'c' }
  const other = { ...a, scope: 'terminal:one', id: 'd' }
  const state = [a, other, b, c].reduce<PanelTabs>(openPanelTab, { tabs: [], selected: {} })
  expect(state.selected).toEqual({ 'task:one': 'c', 'terminal:one': 'd' })
  const previous = closePanelTab(state, c)
  expect(previous.selected[a.scope]).toBe('b')
  const next = closePanelTab({ ...state, selected: { ...state.selected, [a.scope]: 'b' } }, b)
  expect(next.selected[a.scope]).toBe('a')
  const inactive = closePanelTab(next, c)
  expect(inactive.selected).toEqual(next.selected)
  expect(closePanelTab(inactive, a)).toEqual({ tabs: [other], selected: { 'terminal:one': 'd' } })
})

test('inactive page title updates preserve selection and late updates cannot revive closed tabs', () => {
  const tab = {
    kind: 'browser' as const,
    id: 'page',
    scope: 'task:one',
    url: 'http://localhost:3000/',
  }
  const first = openPanelTab({ tabs: [], selected: {} }, tab)
  const second = openPanelTab(first, { ...tab, id: 'other' })
  const renamed = labelPanelTab(second, tab.id, 'Example')
  expect(renamed.tabs[0]).toEqual({ ...tab, label: 'Example' })
  expect(renamed.selected).toBe(second.selected)
  const closed = closePanelTab(renamed, tab)
  expect(labelPanelTab(closed, tab.id, 'Late')).toBe(closed)
})

test('empty browser pages have their own history identity and no implicit search', () => {
  const blank = { kind: 'browser' as const, id: 'start', scope: 'task:one', url: '' }
  const state = openPanelTab({ tabs: [], selected: {} }, blank)
  expect(browserAddress(blank.url)).toBeUndefined()
  const named = labelPanelTab(state, blank.id, 'Browser')
  const next = openPanelTab(named, { ...blank, id: 'second' })
  expect(next.selected[blank.scope]).toBe('second')
  expect(closePanelTab(next, next.tabs[1])).toEqual(named)
})

test('selection searches treat URLs as literal queries', () => {
  expect(searchUrl('https://example.com/?x=a b')).toBe(
    'https://www.google.com/search?q=https%3A%2F%2Fexample.com%2F%3Fx%3Da+b',
  )
})
