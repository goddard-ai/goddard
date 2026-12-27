import { expect, test } from 'bun:test'
import { taskPanelShortcut } from './task-panel'

test('the right panel remains accessible with Git history disabled on macOS', () => {
  const key = { metaKey: true, altKey: true, ctrlKey: false, shiftKey: false, code: 'KeyB', key: '∫' }
  expect(taskPanelShortcut(key, false)).toBe('right')
  expect(taskPanelShortcut({ ...key, altKey: false, key: 'b' }, true)).toBeNull()
  expect(taskPanelShortcut({ ...key, shiftKey: true }, true)).toBeNull()
  const history = { ...key, code: 'KeyG', key: '©' }
  expect(taskPanelShortcut(history, false)).toBeNull()
  expect(taskPanelShortcut(history, true)).toBe('git')
})
