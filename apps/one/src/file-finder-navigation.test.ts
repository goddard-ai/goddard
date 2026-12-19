import { expect, test } from 'bun:test'
import { fileFinderSelection } from './file-finder-navigation'

const key = (
  name: string,
  modifiers: Partial<{
    ctrlKey: boolean
    metaKey: boolean
    altKey: boolean
    shiftKey: boolean
    isComposing: boolean
  }> = {},
) => ({
  key: name,
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  shiftKey: false,
  isComposing: false,
  ...modifiers,
})

test('desktop finder navigation wraps single steps and clamps pages and boundaries', () => {
  expect(fileFinderSelection(key('ArrowUp'), 0, 10)).toBe(9)
  expect(fileFinderSelection(key('ArrowDown'), 9, 10)).toBe(0)
  expect(fileFinderSelection(key('n', { ctrlKey: true }), 0, 10)).toBe(1)
  expect(fileFinderSelection(key('p', { ctrlKey: true }), 0, 10)).toBe(9)
  expect(fileFinderSelection(key('Tab', { shiftKey: true }), 0, 10)).toBe(9)
  expect(fileFinderSelection(key('PageDown'), 5, 10)).toBe(9)
  expect(fileFinderSelection(key('PageUp'), 5, 10)).toBe(0)
  expect(fileFinderSelection(key('Home'), 5, 10)).toBe(0)
  expect(fileFinderSelection(key('End'), 5, 10)).toBe(9)
  expect(fileFinderSelection(key('Tab'), 0, 0)).toBe(0)
})

test('finder navigation leaves composition and unrelated shortcuts alone', () => {
  expect(fileFinderSelection(key('ArrowDown', { isComposing: true }), 0, 3)).toBeNull()
  expect(fileFinderSelection(key('p', { metaKey: true }), 0, 3)).toBeNull()
  expect(fileFinderSelection(key('ArrowUp', { shiftKey: true }), 0, 3)).toBeNull()
  expect(fileFinderSelection(key('a', { ctrlKey: true }), 0, 3)).toBeNull()
})
