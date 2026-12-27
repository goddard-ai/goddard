import { expect, test } from 'bun:test'
import { focusReviewTree, taskPanelShortcut } from './task-panel'

test('the right panel remains accessible with Git history disabled on macOS', () => {
  const key = { metaKey: true, altKey: true, ctrlKey: false, shiftKey: false, code: 'KeyB', key: '∫' }
  expect(taskPanelShortcut(key, false)).toBe('right')
  expect(taskPanelShortcut({ ...key, altKey: false, key: 'b' }, true)).toBeNull()
  expect(taskPanelShortcut({ ...key, shiftKey: true }, true)).toBeNull()
  const history = { ...key, code: 'KeyG', key: '©' }
  expect(taskPanelShortcut(history, false)).toBeNull()
  expect(taskPanelShortcut(history, true)).toBe('git')
})

test('a late review takes focus only from its own loading panel', () => {
  const panel = {} as HTMLElement
  const composer = {} as HTMLElement
  let focused = 0
  const tree = {
    closest: ((selector: string) => selector === 'aside' ? panel : null) as HTMLElement['closest'],
    focus: () => { focused++ },
  }
  focusReviewTree(tree, composer)
  focusReviewTree(tree, null)
  focusReviewTree(null, panel)
  expect(focused).toBe(0)
  focusReviewTree(tree, panel)
  expect(focused).toBe(1)
})
