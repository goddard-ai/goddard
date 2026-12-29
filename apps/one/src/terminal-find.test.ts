import { expect, test } from 'bun:test'
import {
  searchTerminal,
  terminalMatchAt,
  visibleTerminalMatches,
  findTerminalMatches,
  terminalMatchIndex,
} from '../terminal/find'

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
test('terminal Find keeps Unicode spaces and offsets before a blank continuation row', () => {
  for (const space of ['\u00a0', '\u2003', '\u3000']) {
    const rows = ['abc' + space, '    ', 'abc' + space + '   ']
    expect(findTerminalMatches(rows, 'abc').matches).toEqual([
      { start: { row: 0, offset: 0 }, end: { row: 0, offset: 3 } },
      { start: { row: 2, offset: 0 }, end: { row: 2, offset: 3 } },
    ])
    const result = searchTerminal({ rows, query: 'c' + space, revision: 1 })
    expect(result.count).toBe(2)
    expect(terminalMatchAt(result, 0)).toEqual({
      start: { row: 0, offset: 2 },
      end: { row: 0, offset: 4 },
    })
    expect(findTerminalMatches(rows, ' ').matches).toEqual([])
  }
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

test('transferred terminal results preserve revisions and UTF-16 coordinates', () => {
  const result = searchTerminal({ rows: ['ab😀', '😀  '], query: '😀😀', revision: 7 })
  const received = structuredClone(result, { transfer: [result.offsets.buffer] })
  expect(received.revision).toBe(7)
  expect(received.count).toBe(1)
  expect(terminalMatchAt(received, 0)).toEqual({
    start: { row: 0, offset: 2 },
    end: { row: 1, offset: 2 },
  })
})

test('highlight ranges stay local to the viewport even with 20,000 results', () => {
  const result = searchTerminal({ rows: Array(20001).fill('x '), query: 'x', revision: 1 })
  expect(result.limited).toBe(true)
  expect(result.count).toBe(20000)
  expect(visibleTerminalMatches(result, 15001, 15003)).toEqual({ start: 15000, end: 15003 })
  expect(visibleTerminalMatches(result, 20001, 20020)).toEqual({ start: 20000, end: 20000 })
  expect(visibleTerminalMatches(result, -5, 1)).toEqual({ start: 0, end: 1 })
})
test('a wrapped hit crossing the viewport remains highlighted', () => {
  const result = searchTerminal({
    rows: ['abcd', 'efgh', 'ijkl', 'mnop '],
    query: 'bcdefghijk',
    revision: 2,
  })
  expect(result.count).toBe(1)
  expect(visibleTerminalMatches(result, 1, 1)).toEqual({ start: 0, end: 1 })
  expect(visibleTerminalMatches(result, 3, 3)).toEqual({ start: 1, end: 1 })
})
