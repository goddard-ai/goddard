import { expect, test } from 'bun:test'
import { filesWidthLimit, readDesktopFilesWidth, writeDesktopFilesWidth } from './desktop-files-layout'

test('the Files panel migrates the right-panel width independently per preview scope', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
  }
  const legacy = () => ({ app_state_version: 1, right_panel_width: 612, sidebar_width: 310 })
  expect(readDesktopFilesWidth(storage, 'scope-a', legacy)).toBe(612)
  writeDesktopFilesWidth(storage, 'scope-a', 500)
  expect(readDesktopFilesWidth(storage, 'scope-a', legacy)).toBe(500)
  expect(readDesktopFilesWidth(storage, 'scope-b', legacy)).toBe(612)
  expect(readDesktopFilesWidth(storage, 'scope-b')).toBeNull()
})

test('the Files panel width accounts for the visible sidebar and main column', () => {
  expect(filesWidthLimit(1380, 252)).toBe(768)
  expect(filesWidthLimit(1380, 0)).toBe(1000)
  expect(filesWidthLimit(700, 252)).toBe(280)
})
