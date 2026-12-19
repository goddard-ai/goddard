import { expect, test } from 'bun:test'
import { createTerminalEscape } from '../terminal/escape'

test('docked Escape hides idle shells and passes the first press to a running shell', () => {
  const escape = createTerminalEscape()
  expect(escape.press(10)).toBe('ignore')
  escape.configure(true, false)
  expect(escape.press(10)).toBe('hide')
  escape.configure(true, true)
  expect(escape.press(100)).toBe('arm')
  expect(escape.press(3099)).toBe('hide')
  expect(escape.press(4000)).toBe('arm')
  expect(escape.expire(6999)).toBe(false)
  expect(escape.expire(7000)).toBe(true)
  expect(escape.press(7001)).toBe('arm')
  escape.configure(false, true)
  expect(escape.press(7002)).toBe('ignore')
  escape.configure(true, true)
  expect(escape.press(7003)).toBe('arm')
  escape.configure(true, true, 9000)
  expect(escape.deadline()).toBe(9000)
  expect(escape.press(8999)).toBe('hide')
})
