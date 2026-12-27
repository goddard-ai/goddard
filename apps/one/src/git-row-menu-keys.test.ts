import { expect, test } from 'bun:test'
import { opensRowMenu, rowMenuIndex } from './git-row-menu-keys'

const shortcut = {
  key: 'F10',
  shiftKey: true,
  altKey: false,
  ctrlKey: false,
  metaKey: false,
  defaultPrevented: false,
}

test('Git rows accept Shift+F10 and the dedicated context menu key', () => {
  expect(opensRowMenu(shortcut)).toBe(true)
  expect(opensRowMenu({ ...shortcut, key: 'ContextMenu', shiftKey: false })).toBe(true)
  expect(opensRowMenu({ ...shortcut, shiftKey: false })).toBe(false)
  expect(opensRowMenu({ ...shortcut, key: 'Enter' })).toBe(false)
})

test('Git rows leave handled, composing and modified shortcuts alone', () => {
  expect(opensRowMenu(shortcut, true)).toBe(false)
  for (const key of ['ctrlKey', 'altKey', 'metaKey', 'defaultPrevented']) {
    expect(opensRowMenu({ ...shortcut, [key]: true })).toBe(false)
  }
})

test('menu navigation skips unavailable actions in both directions and wraps', () => {
  const items = [{ disabled: true }, {}, { disabled: true }, {}, { disabled: true }]
  expect(rowMenuIndex(items, -1, 'Home')).toBe(1)
  expect(rowMenuIndex(items, -1, 'End')).toBe(3)
  expect(rowMenuIndex(items, 1, 'ArrowDown')).toBe(3)
  expect(rowMenuIndex(items, 3, 'ArrowDown')).toBe(1)
  expect(rowMenuIndex(items, 1, 'ArrowUp')).toBe(3)
  expect(rowMenuIndex(items, 3, 'ArrowUp')).toBe(1)
  expect(rowMenuIndex(items, -1, 'ArrowUp')).toBe(3)
  expect(rowMenuIndex(items, 1, 'Enter')).toBeNull()
})

test('a blocked menu cannot focus a disabled or missing item', () => {
  expect(rowMenuIndex([], -1, 'Home')).toBeNull()
  expect(rowMenuIndex([{ disabled: true }], 0, 'ArrowUp')).toBeNull()
  expect(rowMenuIndex([{}, { disabled: true }], 0, 'ArrowDown')).toBe(0)
})
