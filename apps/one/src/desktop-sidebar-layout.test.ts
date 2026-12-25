import { expect, test } from 'bun:test'
import { readDesktopSidebarLayout, sidebarWidthLimit, writeDesktopSidebarLayout } from './desktop-sidebar-layout'

test('imports a legacy sidebar layout once and prefers the scoped One layout afterward', () => {
  const entries = new Map<string, string>()
  const storage = {
    getItem: (key: string) => entries.get(key) ?? null,
    setItem: (key: string, value: string) => { entries.set(key, value) },
  }
  const legacy = () => ({ app_state_version: 1, sidebar_visible: false, sidebar_width: 330 })
  expect(readDesktopSidebarLayout(storage, 'alpha', legacy)).toEqual({ visible: false, width: 330 })
  writeDesktopSidebarLayout(storage, 'alpha', { visible: true, width: 280 })
  expect(readDesktopSidebarLayout(storage, 'alpha', legacy)).toEqual({ visible: true, width: 280 })
  expect(readDesktopSidebarLayout(storage, 'beta')).toEqual({ visible: true, width: 252 })
  expect(readDesktopSidebarLayout(storage, 'beta', () => ({
    app_state_version: 1, sidebar_width: 900,
  })).width).toBe(420)
})

test('resizing preserves room for the main panel within desktop sidebar limits', () => {
  expect(sidebarWidthLimit(900)).toBe(420)
  expect(sidebarWidthLimit(620)).toBe(260)
  expect(sidebarWidthLimit(400)).toBe(180)
})
