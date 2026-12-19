import { expect, test } from 'bun:test'
import { findFileRegex, replaceFileRegex } from './file-regex-search'

const flags = { matchCase: false, wholeWord: false }

test('regex search supports UTF-16 offsets, multiline, case and word boundaries', () => {
  const text = '😀 αβ\nCat catapult CAT\n'
  expect(
    findFileRegex({ text, query: '\\p{Greek}+', ...flags }).matches,
  ).toEqual([{ start: 3, end: 5 }])
  expect(findFileRegex({ text, query: '^cat', ...flags }).matches).toHaveLength(
    1,
  )
  expect(
    findFileRegex({ text, query: 'cat', ...flags, wholeWord: true }).matches,
  ).toHaveLength(2)
  expect(
    findFileRegex({ text, query: 'CAT', ...flags, matchCase: true }).matches,
  ).toHaveLength(1)
  expect(() => findFileRegex({ text, query: '(', ...flags })).toThrow('Invalid')
})

test('regex replacement expands Rust-style captures and skips empty matches', () => {
  const input = {
    text: 'a1 b22',
    query: '(?P<letter>[a-z])(\\d+)',
    replacement: '${letter}-$2-$$-$missing',
    ...flags,
  }
  expect(replaceFileRegex(input)).toEqual({ text: 'a-1-$- b-22-$-', count: 2 })
  expect(replaceFileRegex({ ...input, only: { start: 0, end: 2 } })).toEqual({
    text: 'a-1-$- b22',
    count: 1,
  })
  expect(
    replaceFileRegex({ ...input, text: 'bb', query: 'a*', replacement: 'x' }),
  ).toEqual({ text: 'bb', count: 0 })
})

test('regex result cap does not truncate replacement', () => {
  const text = 'a '.repeat(20_001)
  const input = { text, query: 'a', ...flags }
  expect(findFileRegex(input)).toMatchObject({ limited: true })
  expect(replaceFileRegex({ ...input, replacement: 'b' })).toEqual({
    text: 'b '.repeat(20_001),
    count: 20_001,
  })
})

test('regex shorthand classes use desktop Unicode semantics', () => {
  const text = 'é٣\u2003 cat'
  expect(findFileRegex({ text, query: '\\w+', ...flags }).matches).toEqual([
    { start: 0, end: 2 },
    { start: 4, end: 7 },
  ])
  expect(findFileRegex({ text, query: '\\d\\s', ...flags }).matches).toEqual([
    { start: 1, end: 3 },
  ])
  expect(
    findFileRegex({ text, query: '[\\w]+', ...flags }).matches,
  ).toHaveLength(2)
  expect(() => findFileRegex({ text, query: '\\bcat', ...flags })).toThrow(
    'word-boundary',
  )
  expect(() => findFileRegex({ text, query: '[\\W]', ...flags })).toThrow(
    'not available',
  )
})

test('regex case folding and replacement preserve Unicode text', () => {
  const text = '😀 É é'
  const input = { text, query: '(é)', ...flags }
  expect(findFileRegex(input).matches).toEqual([
    { start: 3, end: 4 },
    { start: 5, end: 6 },
  ])
  expect(replaceFileRegex({ ...input, replacement: '<$1>' }).text).toBe(
    '😀 <É> <é>',
  )
})
