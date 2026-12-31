import { expect, test } from 'bun:test'
import { keyboardOptions } from './keyboard-options'

const plain = { metaKey: false, altKey: false, ctrlKey: false, shiftKey: false }
function key(key: string, modifiers = {}) {
  return { ...plain, key, ...modifiers }
}
function configured(...overrides: unknown[]) {
  return keyboardOptions(
    new TextEncoder().encode(JSON.stringify({ schema_version: 1, overrides }))
      .buffer as ArrayBuffer,
  )
}

test('keyboard option fields and cards dismiss immediately and suppress repeat confirmation', () => {
  const menu = keyboardOptions()
  for (const editing of [true, false]) {
    expect(menu.match(key('Escape'), editing)).toBe('dismiss')
    expect(menu.match(key('Escape', { metaKey: true }), editing)).toBe('dismiss')
    expect(menu.match(key('ArrowDown', { repeat: true }), editing)).toBe('next')
    expect(menu.match(key('ArrowUp'), editing)).toBe('previous')
    expect(menu.match(key('Enter'), editing)).toBe('confirm')
    expect(menu.match(key('Enter', { repeat: true }), editing)).toBe('prefix')
    expect(menu.match(key('Enter', { isComposing: true }), editing)).toBeNull()
    expect(menu.match(key('Escape', { defaultPrevented: true }), editing)).toBeNull()
  }
})

test('only a model modal steps backward on Option Shift Tab', () => {
  const menu = keyboardOptions()
  const back = key('Tab', { shiftKey: true, altKey: true })
  expect(menu.match(back, true, true)).toBe('backward')
  expect(menu.match(back, true)).toBeNull()
  expect(menu.match({ ...back, shiftKey: false }, true, true)).toBeNull()
  expect(menu.match({ ...back, ctrlKey: true }, true, true)).toBeNull()
})

test('field overrides do not leak into the card and partial confirmations reset on focus changes', () => {
  const context = 'KeyboardOptions > TextInput'
  const menu = configured(
    { command_id: 'menu.select_next', context, operation: 'replace', sequence: [['ctrl', 'n']] },
    { command_id: 'menu.select_previous', context, operation: 'unbind' },
    {
      command_id: 'menu.confirm',
      context,
      operation: 'replace',
      sequence: [
        ['cmd', 'g'],
        ['cmd', 'r'],
      ],
    },
    {
      command_id: 'menu.dismiss',
      context: 'KeyboardOptions',
      operation: 'add',
      sequence: [['cmd', 'd']],
    },
  )
  expect(menu.match(key('ArrowDown'), true)).toBeNull()
  expect(menu.match(key('ArrowUp'), true)).toBeNull()
  expect(menu.match(key('n', { ctrlKey: true }), true)).toBe('next')
  expect(menu.match(key('n', { ctrlKey: true }), false)).toBeNull()
  expect(menu.match(key('ArrowDown'), false)).toBe('next')
  expect(menu.match(key('d', { metaKey: true }), true)).toBe('dismiss')
  expect(menu.match(key('d', { metaKey: true }), false)).toBe('dismiss')
  expect(menu.match(key('Enter'), true)).toBeNull()
  const start = key('g', { metaKey: true })
  const finish = key('r', { metaKey: true })
  expect(menu.match(start, true)).toBe('prefix')
  expect(menu.match(finish, false)).toBeNull()
  expect(menu.match(start, true)).toBe('prefix')
  menu.reset()
  expect(menu.match(finish, true)).toBeNull()
  expect(menu.match(start, true)).toBe('prefix')
  expect(menu.match(finish, true)).toBe('confirm')
})
