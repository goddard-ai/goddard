import { expect, test } from 'bun:test'
import { paletteLineJump, registerLineJump } from './palette-file'

test('Go to Line only opens the editor that supplied the palette command', () => {
  const opened: string[] = []
  const closeFirst = registerLineJump(() => { opened.push('first') })
  try {
    const first = paletteLineJump()
    first?.()
    const closeSecond = registerLineJump(() => { opened.push('second') })
    try {
      expect(paletteLineJump()).toBeNull()
      first?.()
      closeFirst()
      first?.()
      paletteLineJump()?.()
      expect(opened).toEqual(['first', 'second'])
    } finally {
      closeSecond()
    }
  } finally {
    closeFirst()
  }
})
