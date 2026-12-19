import { expect, test } from 'bun:test'
import { filePositionOffset, splitFilePosition } from './file-position'

test('separates desktop line and column suffixes without breaking colon paths', () => {
  expect(splitFilePosition('src/main.ts')).toEqual({ path: 'src/main.ts' })
  expect(splitFilePosition('src/main.ts:12:4')).toEqual({
    path: 'src/main.ts',
    line: 12,
    column: 4,
  })
  expect(splitFilePosition('src/main.ts:12:')).toEqual({ path: 'src/main.ts', line: 12 })
  expect(splitFilePosition('src/main.ts:')).toEqual({ path: 'src/main.ts' })
  expect(splitFilePosition('foo:bar:12')).toEqual({ path: 'foo:bar', line: 12 })
  expect(splitFilePosition('foo:12:bar')).toEqual({ path: 'foo:12:bar' })
  expect(splitFilePosition('src/main.ts:99999999999999999999')).toEqual({
    path: 'src/main.ts',
    line: undefined,
  })
})

test('clamps line and Unicode character columns to DOM UTF-16 offsets', () => {
  const text = 'first\nA😀éB\nlast'
  expect(filePositionOffset(text, 0, 0)).toBe(0)
  expect(filePositionOffset(text, 2, 1)).toBe(6)
  expect(filePositionOffset(text, 2, 3)).toBe(9)
  expect(filePositionOffset(text, 2, 99)).toBe(11)
  expect(filePositionOffset(text, 99, 1)).toBe(text.length)
  expect(filePositionOffset('', 2, 1)).toBe(0)
})
