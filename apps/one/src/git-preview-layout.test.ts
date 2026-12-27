import { expect, test } from 'bun:test'
import { previewLayout, quietDelay, previewRowLimit } from './git-preview-layout'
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
