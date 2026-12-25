import { expect, test } from 'bun:test'
import { filesWidthLimit, readDesktopPanelWidth, reviewPanelWidth, writeDesktopPanelWidth } from './desktop-files-layout'

test('the Files panel migrates the right-panel width independently per preview scope', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
  }
  const legacy = () => ({ app_state_version: 1, right_panel_width: 612, sidebar_width: 310 })
  expect(readDesktopPanelWidth(storage, 'scope-a', 'files', legacy)).toBe(612)
  writeDesktopPanelWidth(storage, 'scope-a', 'files', 500)
  expect(readDesktopPanelWidth(storage, 'scope-a', 'files', legacy)).toBe(500)
  expect(readDesktopPanelWidth(storage, 'scope-b', 'files', legacy)).toBe(612)
  expect(readDesktopPanelWidth(storage, 'scope-b', 'files')).toBeNull()
})

test('the Files panel width accounts for the visible sidebar and main column', () => {
  expect(filesWidthLimit(1380, 252)).toBe(768)
  expect(filesWidthLimit(1380, 0)).toBe(1000)
  expect(filesWidthLimit(700, 252)).toBe(280)
})

test('Git imports its own legacy width or the shared width from pre-split state', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
  }
  const legacy = () => ({ app_state_version: 1, right_panel_width: 612, git_panel_width: 382 })
  expect(readDesktopPanelWidth(storage, 'scope', 'git', legacy)).toBe(382)
  expect(readDesktopPanelWidth(storage, 'scope', 'files', legacy)).toBe(612)
  expect(readDesktopPanelWidth(storage, 'scope', 'git', () => ({
    app_state_version: 1, right_panel_width: 640,
  }))).toBe(640)
  writeDesktopPanelWidth(storage, 'scope', 'git', 420)
  expect(readDesktopPanelWidth(storage, 'scope', 'git', legacy)).toBe(420)
  expect(readDesktopPanelWidth(storage, 'scope', 'files', legacy)).toBe(612)
})

test('review starts wide and honors a narrower user resize within the available space', () => {
  expect(reviewPanelWidth(null, false, 1000)).toBe(820)
  expect(reviewPanelWidth(900, false, 1000)).toBe(900)
  expect(reviewPanelWidth(400, false, 600)).toBe(600)
  expect(reviewPanelWidth(440, true, 600)).toBe(440)
  expect(reviewPanelWidth(700, true, 500)).toBe(500)
})
