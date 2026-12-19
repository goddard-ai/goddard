import { expect, test } from 'bun:test'
import { visibleTerminalMatches, findTerminalMatches, terminalMatchIndex } from '../terminal/find'

test('literal terminal search spans occupied edges but stops at padded line endings', () => {
  const { matches, limited } = findTerminalMatches(
    ['123456AB', '.CD     ', 'ABxCD   ', 'AB.     ', 'CD      ', 'AB.CD   '],
    'ab.cd',
  )
  expect(limited).toBe(false)
  expect(matches).toEqual([
    { start: { row: 0, offset: 6 }, end: { row: 1, offset: 3 } },
    { start: { row: 5, offset: 0 }, end: { row: 5, offset: 5 } },
  ])
})
test('rightmost non-overlapping hits retain DOM offsets around wide and supplementary characters', () => {
  expect(findTerminalMatches(['二😀aaa  '], 'aa').matches).toEqual([
    { start: { row: 0, offset: 4 }, end: { row: 0, offset: 6 } },
  ])
  expect(findTerminalMatches(['ab😀', '😀  '], '😀').matches).toEqual([
    { start: { row: 0, offset: 2 }, end: { row: 0, offset: 4 } },
    { start: { row: 1, offset: 0 }, end: { row: 1, offset: 2 } },
  ])
  expect(findTerminalMatches(['abc '], '').matches).toEqual([])
})
test('terminal find keeps the newest 20,000 hits and only reports truncation on overflow', () => {
  expect(findTerminalMatches(['x'.repeat(20000)], 'x').limited).toBe(false)
  const result = findTerminalMatches(['x'.repeat(20001)], 'x')
  expect(result.limited).toBe(true)
  expect(result.matches.length).toBe(20000)
  expect(result.matches[0].start.offset).toBe(1)
})
test('initial find reveals the newest result and wraps in both directions', () => {
  expect(terminalMatchIndex(0, null, 0)).toBeNull()
  expect(terminalMatchIndex(3, null, 0)).toBe(2)
  expect(terminalMatchIndex(3, 2, 1)).toBe(0)
  expect(terminalMatchIndex(3, 0, -4)).toBe(2)
  expect(terminalMatchIndex(2, 8, 0)).toBe(1)
})

test('highlight ranges stay local to the viewport even with 20,000 results', () => {
  const { matches } = findTerminalMatches(Array(20000).fill('x '), 'x')
  expect(visibleTerminalMatches(matches, 15000, 15002)).toEqual(matches.slice(15000, 15003))
  expect(visibleTerminalMatches(matches, 20000, 20020)).toEqual([])
  expect(visibleTerminalMatches(matches, -5, 0)).toEqual([matches[0]])
})
test('a wrapped hit crossing the viewport remains highlighted', () => {
  const { matches } = findTerminalMatches(['abcd', 'efgh', 'ijkl', 'mnop '], 'bcdefghijk')
  expect(matches.length).toBe(1)
  expect(visibleTerminalMatches(matches, 1, 1)).toEqual(matches)
  expect(visibleTerminalMatches(matches, 3, 3)).toEqual([])
})
