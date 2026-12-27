import { expect, test } from 'bun:test'
import {
  commitCardPlacement,
  previewLayout,
  quietDelay,
  previewRowLimit,
} from './git-preview-layout'
import { hiddenDiffNote } from './diff-presentation'

const viewport = { width: 1200, height: 900 }
const row = { left: 200, width: 800, top: 500, bottom: 531 }
test('turn preview sits above with 30px insets and a 2px overlap, flipping near the top', () => {
  expect(previewLayout(row, viewport)).toEqual({
    position: { left: 230, width: 740, bottom: 398 },
    maxBody: 360,
  })
  expect(previewLayout({ ...row, top: 100, bottom: 131 }, viewport).position).toEqual({
    left: 230,
    width: 740,
    top: 129,
  })
})
test('short window bounds the turn body and reserves non-scrolling chrome', () => {
  const { position, maxBody } = previewLayout(
    { ...row, top: 175, bottom: 206 },
    { ...viewport, height: 381 },
  )
  expect(maxBody).toBe(135)
  expect(position.bottom).toBe(204)
  expect(position.bottom! + maxBody + 34).toBe(381 - 8)
})
test('Git panel preview sits on the left and stays inside small windows', () => {
  const panel = { left: 900, width: 300 }
  expect(previewLayout(row, viewport, panel).position.left).toBe(342)
  const small = previewLayout(row, { width: 450, height: 900 }, { left: 150, width: 300 })
  expect(small.position.width).toBe(240)
  expect(small.position.left).toBe(12)
})
test('turn hover waits out scrolling and counts only rows past the preview limit', () => {
  expect(quietDelay(undefined, 1000)).toBe(0)
  expect(quietDelay(950, 1000)).toBe(350)
  expect(quietDelay(950, 1350)).toBe(0)
  expect(hiddenDiffNote(400 - previewRowLimit)).toBeNull()
  expect(hiddenDiffNote(401 - previewRowLimit)).toBe(
    '1 more line · open Review to read the whole change',
  )
})

test('commit card uses panel width and floats below the row with the desktop insets', () => {
  const trigger = { left: 880, top: 500, bottom: 526, width: 310 }
  expect(commitCardPlacement(trigger, 320, viewport, 120)).toEqual({
    // Align to the row's right edge at 1190, then inset the 320px surface by 8.
    left: 878,
    top: 530,
    width: 304,
  })
  expect(commitCardPlacement({ ...trigger, top: 810, bottom: 836 }, 320, viewport, 120).top).toBe(
    686,
  )
})

test('commit card shifts into a short window and prefers below when neither edge wins', () => {
  const trigger = { left: 0, top: 97, bottom: 123, width: 240 }
  const small = { width: 240, height: 220 }
  expect(commitCardPlacement(trigger, 320, small, 160)).toEqual({
    left: 16,
    top: 52,
    width: 208,
  })
  expect(commitCardPlacement(trigger, 320, small, 240).top).toBe(8)
  expect(commitCardPlacement({ ...trigger, top: 110, bottom: 136 }, 320, small, 160).top).toBe(8)
})

test('commit card aligns against the opposite horizontal edge if it avoids clipping', () => {
  const narrow = { left: 850, width: 220, top: 160, bottom: 186 }
  expect(commitCardPlacement(narrow, 400, viewport, 80)).toEqual({
    left: 678,
    top: 190,
    width: 384,
  })
})
