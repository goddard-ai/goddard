import { expect, test } from 'bun:test'
import { fitGitTop, gitTopLimit, readGitTop, resizeGitTop, writeGitTop } from './git-panel-height'

test('Git split imports legacy desktop height and persists adjustments by scope', () => {
  const values = new Map<string, string>()
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value)
    },
  }
  const legacy = { app_state_version: 1, git_panel_top_height: 443 }
  expect(readGitTop(storage, 'local', legacy)).toBe(443)
  writeGitTop(storage, 'local', 510)
  expect(readGitTop(storage, 'local', legacy)).toBe(510)
  expect(readGitTop(storage, 'remote', legacy)).toBe(443)
  expect(readGitTop(storage, 'remote', { ...legacy, app_state_version: 2 })).toBe(280)
  expect(readGitTop({ getItem: () => 'NaN' }, 'local', legacy)).toBe(280)
  expect(legacy.git_panel_top_height).toBe(443)
})

test('fitting the split keeps room for history without overwriting the requested height', () => {
  expect(gitTopLimit(210)).toBe(140)
  expect(gitTopLimit(500)).toBe(312)
  expect(gitTopLimit(2000)).toBe(1200)
  expect(fitGitTop(470, gitTopLimit(500))).toBe(312)
  expect(fitGitTop(470, gitTopLimit(700))).toBe(470)
  expect(fitGitTop(-1)).toBe(280)
})

test('horizontal separator handles arrows and endpoints within the available space', () => {
  expect(resizeGitTop('ArrowUp', 145, 370)).toBe(140)
  expect(resizeGitTop('ArrowDown', 200, 370)).toBe(210)
  expect(resizeGitTop('Home', 280, 370)).toBe(140)
  expect(resizeGitTop('End', 280, 370)).toBe(370)
  expect(resizeGitTop('ArrowLeft', 280, 370)).toBeNull()
})
