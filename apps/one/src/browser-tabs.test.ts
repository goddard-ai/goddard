import { expect, test } from 'bun:test'
import {
  addBrowserTab,
  browserAddress,
  closeBrowserTab,
  labelBrowserTab,
  type BrowserTabs,
} from './browser-tabs'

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
  const a = { scope: 'task:one', id: 'a', url: 'http://localhost:4000/' }
  const b = { ...a, id: 'b' }
  const c = { ...a, id: 'c' }
  const other = { ...a, scope: 'terminal:one', id: 'd' }
  const state = [a, other, b, c].reduce<BrowserTabs>(addBrowserTab, { tabs: [], selected: {} })
  expect(state.selected).toEqual({ 'task:one': 'c', 'terminal:one': 'd' })
  const previous = closeBrowserTab(state, c)
  expect(previous.selected[a.scope]).toBe('b')
  const next = closeBrowserTab({ ...state, selected: { ...state.selected, [a.scope]: 'b' } }, b)
  expect(next.selected[a.scope]).toBe('c')
  const inactive = closeBrowserTab(next, a)
  expect(inactive.selected).toEqual(state.selected)
  expect(closeBrowserTab(inactive, c)).toEqual({ tabs: [other], selected: { 'terminal:one': 'd' } })
})

test('inactive page title updates preserve selection and late updates cannot revive closed tabs', () => {
  const tab = { id: 'page', scope: 'task:one', url: 'http://localhost:3000/' }
  const first = addBrowserTab({ tabs: [], selected: {} }, tab)
  const second = addBrowserTab(first, { ...tab, id: 'other' })
  const renamed = labelBrowserTab(second, tab.id, 'Example')
  expect(renamed.tabs[0]).toEqual({ ...tab, label: 'Example' })
  expect(renamed.selected).toBe(second.selected)
  const closed = closeBrowserTab(renamed, tab)
  expect(labelBrowserTab(closed, tab.id, 'Late')).toBe(closed)
})

test('empty browser pages have their own history identity and no implicit search', () => {
  const blank = { id: 'start', scope: 'task:one', url: '' }
  const state = addBrowserTab({ tabs: [], selected: {} }, blank)
  expect(browserAddress(blank.url)).toBeUndefined()
  const named = labelBrowserTab(state, blank.id, 'Browser')
  const next = addBrowserTab(named, { ...blank, id: 'second' })
  expect(next.selected[blank.scope]).toBe('second')
  expect(closeBrowserTab(next, next.tabs[1])).toEqual(named)
})
