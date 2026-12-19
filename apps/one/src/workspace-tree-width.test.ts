import { expect, test } from 'bun:test'
import { fittedTreeWidth } from './workspace-tree-width'

test('fits the desktop tree bounds while preserving editor space', () => {
  expect(fittedTreeWidth(460, 184)).toBe(184)
  expect(fittedTreeWidth(460, 400)).toBe(320)
  expect(fittedTreeWidth(280, 184)).toBe(140)
  expect(fittedTreeWidth(280, NaN)).toBe(140)
  expect(fittedTreeWidth(800, 400)).toBe(360)
  expect(fittedTreeWidth(0, 184)).toBe(184)
})
