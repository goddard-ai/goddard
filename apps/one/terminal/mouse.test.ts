import { expect, test } from 'bun:test'
import { mouseReport, TerminalMouse } from './mouse'

const origin = { col: 1, row: 1 }
const pointer = { button: 0, buttons: 0, altKey: false, ctrlKey: false, shiftKey: false }

test('mouse reports follow tracking mode and suppress repeat moves within a cell', () => {
  const mouse = new TerminalMouse()
  const drag = { ...pointer, buttons: 1 }
  expect(mouse.report(0, 'sgr', origin, pointer, 'press')).toBe('')
  expect(mouse.report(1000, 'sgr', origin, drag, 'move')).toBe('')
  expect(mouse.report(1002, 'sgr', origin, pointer, 'move')).toBe('')
  expect(mouse.report(1003, 'sgr', origin, pointer, 'move')).toBe('\x1b[<35;1;1M')
  expect(mouse.report(1003, 'sgr', origin, pointer, 'move')).toBe('')
  expect(mouse.report(1003, 'sgr', origin, pointer, 'release')).toBe('\x1b[<0;1;1m')
  expect(mouse.report(1002, 'sgr', origin, drag, 'move')).toBe('\x1b[<32;1;1M')
  mouse.reset()
  expect(mouse.report(1002, 'sgr', origin, { ...drag, buttons: 4 }, 'move')).toBe('\x1b[<33;1;1M')
  expect(mouse.report(1002, 'sgr', { col: 1, row: 0 }, drag, 'move')).toBe('')
})

test('wheel fractions accumulate and Shift bypasses application input', () => {
  const mouse = new TerminalMouse()
  const scroll = (lines: number, shiftKey = false) =>
    mouse.report(
      1000,
      'sgr',
      origin,
      { ...pointer, ctrlKey: true, altKey: true, shiftKey },
      'wheel',
      lines,
    )
  expect(scroll(-0.5)).toBe('')
  expect(scroll(3, true)).toBe('')
  expect(scroll(-1.5)).toBe('\x1b[<88;1;1M'.repeat(2))
  expect(scroll(1)).toBe('\x1b[<89;1;1M')
})

test('X10 and UTF-8 coordinates use the desktop byte boundaries and release button', () => {
  const report = (col: number, row: number, utf8 = false) =>
    mouseReport(utf8 ? 'utf8' : 'x10', { col, row }, 1, true, 0)
  expect(report(95, 96)).toBe('\x1b[M#\x7f\x80')
  expect(report(223, 1)).toBe('\x1b[M#\xff!')
  expect(report(224, 1)).toBe('')
  expect(report(95, 96, true)).toBe('\x1b[M#\x7f\xc2\x80')
  expect(report(2015, 1, true)).toBe('\x1b[M#\xdf\xbf!')
  expect(report(1, 2016, true)).toBe('')
})
