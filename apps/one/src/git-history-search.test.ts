import { expect, test } from 'bun:test'
import { historySearchKey, historySelection } from './git-history-search'

function key(key: string) {
  return { key, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, repeat: false }
}
test('commit search arrows wrap at both edges and recover from a shorter result set', () => {
  expect(historySearchKey(key('ArrowUp'), false, 'fix', 4, false)).toBe(-1)
  expect(historySearchKey({ ...key('ArrowDown'), repeat: true }, false, 'fix', 4, false)).toBe(1)
  expect(historySelection(0, 4, -1)).toBe(3)
  expect(historySelection(3, 4, 1)).toBe(0)
  expect(historySelection(8, 3, -1)).toBe(1)
  expect(historySelection(0, 1, -1)).toBe(0)
  expect(historySearchKey(key('ArrowDown'), false, 'fix', 0, false)).toBeNull()
})
test('Enter retries a failed first page but opens a loaded selection after a later page fails', () => {
  const enter = key('Enter')
  expect(historySearchKey(enter, false, 'fix', 0, true)).toBe('retry')
  expect(historySearchKey(enter, false, 'fix', 2, true)).toBe('open')
  expect(historySearchKey(enter, false, 'fix', 0, false)).toBeNull()
  expect(historySearchKey({ ...enter, repeat: true }, false, 'fix', 2, false)).toBeNull()
})
test('Escape clears nonempty input and composition or modified keys pass through', () => {
  expect(historySearchKey(key('Escape'), false, ' ', 0, false)).toBe('clear')
  expect(historySearchKey(key('Escape'), false, '', 0, false)).toBeNull()
  for (const name of ['Escape', 'Enter', 'ArrowUp', 'ArrowDown']) {
    expect(historySearchKey(key(name), true, 'a', 2, false)).toBeNull()
    expect(historySearchKey({ ...key(name), metaKey: true }, false, 'a', 2, false)).toBeNull()
  }
})
