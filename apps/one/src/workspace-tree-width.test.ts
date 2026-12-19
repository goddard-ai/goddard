import { workspaceTreeState } from './workspace-tree-state'
import { expect, test } from 'bun:test'
import { fittedTreeWidth, reviewTreeBounds, treeResizeKey } from './workspace-tree-width'

test('fits the desktop tree bounds while preserving editor space', () => {
  expect(fittedTreeWidth(460, 184)).toBe(184)
  expect(fittedTreeWidth(460, 400)).toBe(320)
  expect(fittedTreeWidth(280, 184)).toBe(140)
  expect(fittedTreeWidth(280, NaN)).toBe(140)
  expect(fittedTreeWidth(800, 400)).toBe(360)
  expect(fittedTreeWidth(0, 184)).toBe(184)
})

test('Review uses a 220px floor only when the diff still has room', () => {
  expect(reviewTreeBounds(820, 184)).toEqual({ minimum: 220, maximum: 360, width: 220 })
  expect(reviewTreeBounds(420, 340)).toEqual({ minimum: 220, maximum: 280, width: 280 })
  expect(reviewTreeBounds(310, 340)).toEqual({ minimum: 170, maximum: 170, width: 170 })
  expect(reviewTreeBounds(250, 184).width).toBe(140)
})
test('keyboard resizing matches right-aligned tree drag direction and respects both limits', () => {
  expect(treeResizeKey('ArrowLeft', 270, 220, 360)).toBe(280)
  expect(treeResizeKey('ArrowRight', 225, 220, 360)).toBe(220)
  expect(treeResizeKey('ArrowLeft', 355, 220, 360)).toBe(360)
  expect(treeResizeKey('Home', 260, 140, 360)).toBe(140)
  expect(treeResizeKey('End', 260, 220, 310)).toBe(310)
  expect(treeResizeKey('Tab', 260, 220, 310)).toBeNull()
})
test('Review keeps Files width across temporary layout constraints and isolates other tasks', () => {
  const files = workspaceTreeState('local', 'resize', '/checkout')
  files.setWidth(310)
  const review = workspaceTreeState('local', 'resize', '/checkout')
  expect(reviewTreeBounds(350, review.getSnapshot().width).width).toBe(210)
  expect(reviewTreeBounds(820, review.getSnapshot().width).width).toBe(310)
  review.setWidth(250)
  expect(files.getSnapshot().width).toBe(250)
  expect(workspaceTreeState('remote', 'resize', '/checkout').getSnapshot().width).toBe(184)
  expect(workspaceTreeState('local', 'other', '/checkout').getSnapshot().width).toBe(184)
})
