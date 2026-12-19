import { expect, test } from 'bun:test'
import { shellControlKey } from '../terminal/control-keys'

test('macOS line and word editing preserve composition and modified option arrows', () => {
  const command = {
    key: 'ArrowLeft',
    ctrlKey: false,
    metaKey: true,
    altKey: false,
    shiftKey: false,
    isComposing: false,
  }
  const option = { ...command, metaKey: false, altKey: true }
  expect(shellControlKey(command)).toBe('\x01')
  expect(shellControlKey({ ...command, key: 'ArrowRight' })).toBe('\x05')
  expect(shellControlKey({ ...command, key: 'Backspace' })).toBe('\x15')
  expect(shellControlKey(option)).toBe('\x1bb')
  expect(shellControlKey({ ...option, key: 'ArrowRight' })).toBe('\x1bf')
  expect(shellControlKey({ ...option, shiftKey: true })).toBeNull()
  expect(shellControlKey({ ...option, ctrlKey: true })).toBeNull()
  expect(shellControlKey({ ...command, key: 'Backspace', isComposing: true })).toBeNull()
})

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
