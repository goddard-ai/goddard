import { expect, test } from 'bun:test'
import { previewPosition, updatePreviews, type Preview } from './computer-preview'

test('preview placement accounts for every window, panel, drag and viewport bounds', () => {
  const size = { x: 1200, y: 800 }
  expect(previewPosition(1, size, 320)).toEqual({ x: 560, y: 546 })
  expect(previewPosition(3, size, 320)).toEqual({ x: 532, y: 498 })
  expect(previewPosition(3, size, 320, { x: 1000, y: -50 })).toEqual({ x: 860, y: 8 })
  expect(previewPosition(1, { x: 220, y: 160 }, 0)).toEqual({ x: 8, y: 8 })
})

test('invalid, hidden and dismissed updates cannot replace or reopen a window', () => {
  const cards: Preview[] = [
    { instance: 1, frame: 0, windowId: 7, appName: 'Test', phase: 'running' },
  ]
  const visible = { visible: true, target: { windowId: 7, appName: 'Other' }, phase: 'running' }
  for (const payload of [
    null,
    {},
    { ...visible, visible: false },
    { ...visible, phase: 'unknown' },
    { ...visible, target: null },
    { ...visible, target: { windowId: -1, appName: 'Other' } },
  ]) {
    expect(updatePreviews(cards, payload, new Set())).toBe(cards)
  }
  expect(updatePreviews([], visible, new Set([7]))).toEqual([])
  for (const imageUrl of [
    'file:///fixture',
    'https://example.invalid/',
    'data:image/png;base64,',
    'data:image/svg+xml;base64,invalid',
  ]) {
    expect(updatePreviews(cards, { ...visible, imageUrl }, new Set())[0]?.source).toBeUndefined()
  }
})
