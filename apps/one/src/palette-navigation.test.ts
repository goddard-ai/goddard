import { expect, test } from 'bun:test'
import { paletteKey } from './palette-navigation'
const plain = {
  key: 'Enter',
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: false,
  defaultPrevented: false,
}
function move(key: string, index: number, modifiers: Partial<typeof plain> = {}, count = 12) {
  return paletteKey({ ...plain, key, ...modifiers }, false, 300, index, count)
}
test('single steps wrap, pages clamp by seven, and endpoints stay reachable', () => {
  for (const [key, modifiers] of [
    ['ArrowDown', {}],
    ['Tab', {}],
    ['n', { ctrlKey: true }],
  ] as const)
    expect(move(key, 11, modifiers)).toBe(0)
  for (const [key, modifiers] of [
    ['ArrowUp', {}],
    ['Tab', { shiftKey: true }],
    ['p', { ctrlKey: true }],
  ] as const)
    expect(move(key, 0, modifiers)).toBe(11)
  expect(move('PageDown', 1)).toBe(8)
  expect(move('PageDown', 9)).toBe(11)
  expect(move('PageUp', 9)).toBe(2)
  expect(move('PageUp', 3)).toBe(0)
  expect(move('Home', 8)).toBe(0)
  expect(move('End', 0)).toBe(11)
  expect(move('ArrowUp', 9, {}, 3)).toBe(1)
})
test('opening grace and reserved Shift-Enter never execute a highlighted command', () => {
  expect(paletteKey(plain, false, 249, 0, 2)).toBe('consume')
  expect(paletteKey(plain, false, 250, 0, 2)).toBe('confirm')
  expect(move('Enter', 0, { shiftKey: true })).toBe('consume')
  expect(move('Escape', 0)).toBe('dismiss')
  for (const key of ['Tab', 'PageUp', 'ArrowDown', 'Enter'])
    expect(move(key, 0, {}, 0)).toBe('consume')
})
test('typing, IME, modified navigation and previously handled events stay with the input', () => {
  for (const key of ['n', 'p', 'a']) expect(move(key, 0)).toBeNull()
  expect(paletteKey(plain, true, 500, 0, 2)).toBeNull()
  for (const modifiers of [
    { defaultPrevented: true },
    { metaKey: true },
    { ctrlKey: true },
    { altKey: true },
    { shiftKey: true },
  ])
    expect(move('ArrowDown', 0, modifiers)).toBeNull()
})
