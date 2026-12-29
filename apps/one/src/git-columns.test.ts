import { expect, test } from 'bun:test'
import { gitColumnWidths, columnKey, draggedColumn } from './git-columns'

test('Git tables fix only the desktop columns and keep branch and last commit flexible on Branches', () => {
  expect(gitColumnWidths('worktrees')).toEqual({ branch: 160, changes: 64, tasks: 64, updated: 76 })
  expect(gitColumnWidths('branches')).toEqual({ pull_request: 56, divergence: 96, updated: 76 })
  expect(
    gitColumnWidths('branches', { branch: 60, last_commit: 90, pull_request: 21, updated: 120 }),
  ).toEqual({ pull_request: 40, divergence: 96, updated: 120 })
  expect(gitColumnWidths('worktrees').updated).toBe(76)
})

test('drag deltas stay relative to the press after crossing the minimum and reversing direction', () => {
  const press = { width: 76, x: 240 }
  expect(draggedColumn(press, 100)).toBe(40)
  expect(draggedColumn(press, 239.5)).toBe(75.5)
  expect(draggedColumn(press, 275)).toBe(111)
})

test('unmodified horizontal arrows step by 16 and leave other shortcuts alone', () => {
  expect(columnKey(64, { key: 'ArrowLeft' })).toBe(48)
  expect(columnKey(48, { key: 'ArrowLeft' })).toBe(40)
  expect(columnKey(40, { key: 'ArrowRight' })).toBe(56)
  for (const modifier of ['shiftKey', 'ctrlKey', 'metaKey', 'altKey'])
    expect(columnKey(64, { key: 'ArrowRight', [modifier]: true })).toBeUndefined()
  expect(columnKey(64, { key: 'ArrowDown' })).toBeUndefined()
})
