import { test, expect } from 'bun:test'
import {
  joinPaneGroups,
  paneFrames,
  paneGroup,
  paneIds,
  removePane,
  splitPane,
  taskPaneLimit,
} from './terminal-panes'
test('split the focused pane and promote survivors without flattening nested axes', () => {
  const pair = splitPane([], 'a', 'b', false)
  const group = splitPane(pair, 'b', 'c', true)
  const frames = paneFrames(paneGroup(group, 'c'))
  expect(frames.get('a')).toEqual({ left: '0%', top: '0%', width: '50%', height: '100%' })
  expect(frames.get('c')).toEqual({ left: '50%', top: '50%', width: '50%', height: '50%' })
  const promoted = removePane(group, 'a')
  expect(paneFrames(paneGroup(promoted, 'b')).get('c')).toEqual({
    left: '0%',
    top: '50%',
    width: '100%',
    height: '50%',
  })
  expect(removePane(promoted, 'b')).toEqual([])
  expect(removePane(group, 'c')).toEqual(pair)
})
test('joining terminal groups preserves both trees and rejects overlap or overflow', () => {
  let groups = splitPane([], 'target', 'target-child', true)
  groups = splitPane(groups, 'source', 'source-child', false)
  const target = paneGroup(groups, 'target')
  const source = paneGroup(groups, 'source')
  expect(joinPaneGroups(groups, 'target', 'source', 9)).toEqual([
    { first: target, second: source, down: false },
  ])
  expect(joinPaneGroups(groups, 'target', 'source', 3)).toBeNull()
  expect(joinPaneGroups(groups, 'target', 'target-child', 9)).toBeNull()
})
test('limit includes anchor and rejects extra panes without disturbing unrelated shells', () => {
  let groups = splitPane([], 'x', 'y', true)
  for (let i = 1; i <= 8; i++) groups = splitPane(groups, '0', String(i), false)
  expect(paneIds(paneGroup(groups, '0'))).toHaveLength(9)
  expect(splitPane(groups, '0', '9', true)).toBe(groups)
  expect(splitPane(groups, 'y', '1', false)).toBe(groups)
  expect(paneIds(paneGroup(groups, 'x'))).toEqual(['x', 'y'])
})

test('a task panel can split up to three panes and still open the group as standalone', () => {
  const two = splitPane([], 'a', 'b', false, taskPaneLimit)
  const three = splitPane(two, 'b', 'c', true, taskPaneLimit)
  expect(splitPane(three, 'c', 'd', false, taskPaneLimit)).toBe(three)
  const standalone = splitPane(three, 'c', 'd', false)
  expect(paneIds(standalone[0]!)).toEqual(['a', 'b', 'c', 'd'])
})
