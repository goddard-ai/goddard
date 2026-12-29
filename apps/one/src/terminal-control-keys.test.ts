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
  expect(shellControlKey({ ...option, shiftKey: true })).toBe('\x1b[1;4D')
  expect(shellControlKey({ ...option, ctrlKey: true })).toBe('\x1b[1;7D')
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

const plain = { metaKey: false, altKey: false, ctrlKey: false, shiftKey: false, isComposing: false }
test('terminal navigation uses desktop xterm modifiers and leaves plain arrows to cursor mode', () => {
  for (const [key, final] of Object.entries({
    ArrowUp: 'A',
    ArrowDown: 'B',
    ArrowLeft: 'D',
    ArrowRight: 'C',
    Home: 'H',
    End: 'F',
    F1: 'P',
    F2: 'Q',
    F3: 'R',
    F4: 'S',
  })) {
    const event = { ...plain, key }
    expect(shellControlKey(event)).toBe(key === 'Home' || key === 'End' ? '\x1b[' + final : null)
    expect(shellControlKey({ ...event, ctrlKey: true })).toBe('\x1b[1;5' + final)
    expect(shellControlKey({ ...event, shiftKey: true })).toBe('\x1b[1;2' + final)
    expect(shellControlKey({ ...event, altKey: true, shiftKey: true, ctrlKey: true })).toBe(
      '\x1b[1;8' + final,
    )
  }
  expect(
    shellControlKey({
      ...plain,
      key: 'ArrowLeft',
      altKey: true,
      getModifierState: (k) => k === 'Fn',
    }),
  ).toBe('\x1b[1;3D')
  for (const [key, n] of Object.entries({
    Insert: 2,
    Delete: 3,
    PageUp: 5,
    PageDown: 6,
    F5: 15,
    F6: 17,
    F7: 18,
    F8: 19,
    F9: 20,
    F10: 21,
    F11: 23,
    F12: 24,
  })) {
    expect(shellControlKey({ ...plain, key, ctrlKey: true, shiftKey: true })).toBe(
      '\x1b[' + n + ';6~',
    )
    expect(shellControlKey({ ...plain, key })).toBeNull()
  }
})

test('macOS Option sends Meta letters instead of composed glyphs and preserves control bytes', () => {
  const option = { ...plain, altKey: true, key: '∫', code: 'KeyB' }
  expect(shellControlKey(option)).toBe('\x1bb')
  expect(shellControlKey({ ...option, key: 'Dead', code: 'KeyE' })).toBe('\x1be')
  expect(shellControlKey({ ...option, shiftKey: true })).toBe('\x1bB')
  expect(shellControlKey({ ...option, ctrlKey: true })).toBe('\x1b\x02')
  expect(shellControlKey({ ...option, key: 'q', code: 'KeyA' })).toBe('\x1bq')
  expect(shellControlKey({ ...option, isComposing: true })).toBeNull()
  expect(shellControlKey({ ...option, defaultPrevented: true })).toBeNull()
  expect(shellControlKey({ ...plain, key: ' ', ctrlKey: true })).toBe('\x00')
  expect(shellControlKey({ ...plain, key: '?', ctrlKey: true })).toBe('\x7f')
  expect(shellControlKey({ ...plain, key: 'Enter', shiftKey: true })).toBe('\r')
  expect(shellControlKey({ ...plain, key: 'Enter', shiftKey: true, altKey: true })).toBe('\x1b\r')
})

test('Option punctuation uses the bare key without overriding logical ASCII or composition', () => {
  const option = { ...plain, altKey: true }
  for (const [code, key, bare] of [
    ['Backquote', 'Dead', '`'],
    ['Minus', '–', '-'],
    ['Equal', '≠', '='],
    ['BracketLeft', '“', '['],
    ['BracketRight', '‘', ']'],
    ['Backslash', '«', '\\'],
    ['Semicolon', '…', ';'],
    ['Quote', 'æ', "'"],
    ['Comma', '≤', ','],
    ['Period', '≥', '.'],
    ['Slash', '÷', '/'],
  ] as const) {
    expect(shellControlKey({ ...option, code, key })).toBe('\x1b' + bare)
  }
  const bracket = { ...option, code: 'BracketLeft', key: '“' }
  expect(shellControlKey({ ...bracket, ctrlKey: true })).toBe('\x1b\x1b')
  expect(shellControlKey({ ...bracket, key: '/' })).toBe('\x1b/')
  expect(shellControlKey({ ...bracket, isComposing: true })).toBeNull()
  expect(shellControlKey({ ...bracket, altKey: false })).toBeNull()
  expect(shellControlKey({ ...bracket, code: 'Unidentified' })).toBeNull()
})
