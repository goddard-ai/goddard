import { expect, test } from 'bun:test'
import {
  fileMatches,
  fileMatchAtOrAfter,
  replaceFileMatches,
  scanFileMatches,
  replaceAllFileMatches,
} from './file-search'

test('finds literal text case-insensitively with UTF-16 offsets and optional word boundaries', () => {
  const text = '😀 Cat catapult CAT écat caté cat'
  const options = { matchCase: false, wholeWord: true }
  const result = fileMatches(text, 'cat', options)
  expect(
    result.matches.map(({ start, end }) => text.slice(start, end)),
  ).toEqual(['Cat', 'CAT', 'cat'])
  expect(result.matches[0]).toEqual({ start: 3, end: 6 })
  expect(fileMatches('x.cat .cat', '.cat', options).matches).toEqual([
    { start: 1, end: 5 },
  ])
  expect(
    fileMatches(text, 'CAT', { ...options, matchCase: true }).matches,
  ).toHaveLength(1)
  expect(
    fileMatches('a.b aab', '.', { matchCase: false, wholeWord: false }).matches,
  ).toEqual([{ start: 1, end: 2 }])
})

test('replacement uses source offsets and preserves literal replacement text', () => {
  const text = 'one ONE one'
  const matches = fileMatches(text, 'one', {
    matchCase: false,
    wholeWord: false,
  }).matches
  expect(replaceFileMatches(text, matches, '$1')).toBe('$1 $1 $1')
  expect(
    fileMatches(text, 'one', { matchCase: false, wholeWord: false }, 2),
  ).toMatchObject({ limited: true })
})

test('large scans yield and discard a superseded query', async () => {
  let active = true
  const pending = scanFileMatches(
    'a'.repeat(30_000),
    'a',
    { matchCase: false, wholeWord: true },
    () => active,
  )
  active = false
  expect(await pending).toBeNull()
  const text = 'cat '.repeat(3000)
  const options = { matchCase: false, wholeWord: true }
  expect(await scanFileMatches(text, 'cat', options, () => true)).toEqual(
    fileMatches(text, 'cat', options),
  )
})

test('replace all handles more than the displayed match cap with literal replacement', async () => {
  const text = 'a '.repeat(30_001)
  const result = await replaceAllFileMatches(
    text,
    'a',
    { matchCase: false, wholeWord: false },
    '$1',
    () => true,
  )
  expect(result?.count).toBe(30_001)
  expect(result?.text).toBe('$1 '.repeat(30_001))
})

test('large replacement is discarded when its owner changes or output is too large', async () => {
  let current = true
  const pending = replaceAllFileMatches(
    'a '.repeat(5000),
    'a',
    { matchCase: false, wholeWord: false },
    'b',
    () => current,
  )
  current = false
  expect(await pending).toBeNull()
  await expect(
    replaceAllFileMatches(
      'aaaa',
      'a',
      { matchCase: false, wholeWord: false },
      '123',
      () => true,
      10,
    ),
  ).rejects.toThrow('too large')
})

test('find navigation anchors at or after the caret and wraps', () => {
  const matches = [
    { start: 1, end: 3 },
    { start: 8, end: 10 },
    { start: 14, end: 16 },
  ]
  expect(fileMatchAtOrAfter(matches, 0)).toBe(0)
  expect(fileMatchAtOrAfter(matches, 8)).toBe(1)
  expect(fileMatchAtOrAfter(matches, 9)).toBe(2)
  expect(fileMatchAtOrAfter(matches, 17)).toBe(0)
  expect(fileMatchAtOrAfter([], 1)).toBe(0)
})

test('a rejected whole-word candidate does not consume an overlapping hit', async () => {
  const options = { matchCase: false, wholeWord: true }
  const text = 'xa.A.a.a'
  expect(fileMatches(text, 'a.a', options).matches).toEqual([
    { start: 3, end: 6 },
  ])
  expect(
    await replaceAllFileMatches(text, 'a.a', options, 'ok', () => true),
  ).toEqual({
    text: 'xa.ok.a',
    count: 1,
  })
})
