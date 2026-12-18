import { expect, test } from 'bun:test'
import { shellControlKey } from '../terminal/control-keys'

test('Control-C and Control-V reach the shell without taking over clipboard shortcuts', () => {
  const key = {
    key: 'c',
    ctrlKey: true,
    metaKey: false,
    altKey: false,
    shiftKey: false,
    isComposing: false,
  }
  expect(shellControlKey(key)).toBe('\x03')
  expect(shellControlKey({ ...key, key: 'v' })).toBe('\x16')
  expect(shellControlKey({ ...key, key: 'x' })).toBeNull()
  expect(shellControlKey({ ...key, ctrlKey: false, metaKey: true })).toBeNull()
  expect(shellControlKey({ ...key, shiftKey: true })).toBeNull()
  expect(shellControlKey({ ...key, isComposing: true })).toBeNull()
})
