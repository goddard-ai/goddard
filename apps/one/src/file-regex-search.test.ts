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

test('search and replace share Rust capture names and braced references', () => {
  const input = {
    text: 'a1 b2',
    query: '(?<café>[a-z])(?P<item[0].id>\\d)',
    replacement: '${item[0].id}-${café}-$1-$2-$$-${missing.name}-$g0',
    ...flags,
  }
  const { matches } = findFileRegex(input)
  expect(matches).toEqual([
    { start: 0, end: 2 },
    { start: 3, end: 5 },
  ])
  expect(replaceFileRegex({ ...input, only: matches[1] })).toEqual({
    text: 'a1 2-b-b-2-$--',
    count: 1,
  })
  for (const query of ['(?<1>x)', '(?<a-b>x)', '(?<é>a)(?P<é>b)'])
    expect(() => findFileRegex({ ...input, query })).toThrow('Invalid')
})

test('replacement keeps literal dollars and bounds repeated capture expansion', () => {
  const input = { text: 'ab', query: '(a)(?<g0>b)', ...flags }
  expect(
    replaceFileRegex({ ...input, replacement: '$g0 $$ $0 ${missing} ${open' }),
  ).toEqual({ text: 'b $ ab  ${open', count: 1 })
  expect(() =>
    replaceFileRegex({
      ...input,
      text: 'a'.repeat(8192),
      query: '(?<row.value>a+)',
      replacement: '${row.value}'.repeat(513),
    }),
  ).toThrow('too large')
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
})

test('Unicode shorthand complements combine with other members before class negation', () => {
  const text = 'é𐐀_٣ -🌲a\u0301\u200c'
  const input = { text, query: '[\\W_]+', ...flags }
  expect(findFileRegex(input).matches).toEqual([
    { start: 3, end: 4 },
    { start: 5, end: 9 },
  ])
  expect(
    replaceFileRegex({ ...input, query: '[^\\W\\d_]+', replacement: 'X' }),
  ).toEqual({
    text: 'X_٣ -🌲X',
    count: 2,
  })
  expect(
    replaceFileRegex({ ...input, query: '[\\s\\S]+', replacement: 'all' }).text,
  ).toBe('all')
  expect(
    findFileRegex({ ...input, text: 'W\\', query: '[\\\\W]' }).matches,
  ).toHaveLength(2)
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

test('whole word boundaries participate in alternation and capture replacement', () => {
  const input = {
    text: 'cat cats catapult',
    query: '(cat|cats)',
    ...flags,
    wholeWord: true,
  }
  expect(findFileRegex(input).matches).toEqual([
    { start: 0, end: 3 },
    { start: 4, end: 8 },
  ])
  expect(replaceFileRegex({ ...input, replacement: '<$1>' })).toEqual({
    text: '<cat> <cats> catapult',
    count: 2,
  })
})

test('Unicode word and non-word assertions work inside regexes across UTF-16 pairs', () => {
  const text = '𐐀cat cat𐐀 cat\u0301 cat\u200c cat٣ caté cat🌲'
  const input = { text, query: '\\bcat\\b', ...flags }
  expect(findFileRegex(input).matches).toEqual([
    { start: text.lastIndexOf('cat'), end: text.length - 2 },
  ])
  expect(
    replaceFileRegex({ ...input, query: 'cat\\B', replacement: 'dog' }).text,
  ).toBe('𐐀cat dog𐐀 dog\u0301 dog\u200c dog٣ dogé cat🌲')
  expect(
    findFileRegex({ ...input, text: 'a𐐀 𐐀!', query: '\\b𐐀\\b' }).matches,
  ).toEqual([{ start: 4, end: 6 }])
})
