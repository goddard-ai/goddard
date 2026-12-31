import { expect, test } from 'bun:test'
import { clipboardChecksum, copyComposerPastes, pasteComposerPastes } from './composer-clipboard'
import { splicePastes } from './composer-inline-pastes'
import { prepareComposerSubmission } from './composer-submission'

const text = '😀 hello\nworld!'
const paste = { start: 3, end: 14, revision: 'original' }
const clip = copyComposerPastes(text, 0, text.length, [paste])!

test('GPUI clipboard checksum matches Rust str hashing across word and block boundaries', () => {
  // seahash 4.1.0, SeaHasher::new(), value.hash(&mut hasher), finish().to_be_bytes()
  for (const [value, expected] of [
    ['', '6b42fbfaa766ab0b'],
    ['1234567', '68e9a30257853e38'],
    ['12345678', '5cd07769d8c03ff6'],
    ['123456789', 'cb5511a135e6147b'],
    ['é'.repeat(10000), '5ad3f9c7e60eba71'],
    [clip.fallback, '5f07f4a858cc80ae'],
  ])
    expect(Buffer.from(clipboardChecksum(value)).toString('hex')).toBe(expected)
})

test('copy exports readable text and byte-indexed GPUI metadata only for complete pastes', () => {
  expect(clip.fallback).toBe('😀 \n\n> **Pasted text**\n>\n> hello\n> world\n\n!')
  expect(JSON.parse(clip.metadata)).toEqual({
    goddard_chips: 1,
    fallback: clip.fallback,
    content: {
      text: '😀 \uFFF9!',
      atoms: [[5, { PastedText: { text: 'hello\nworld', category: null } }]],
    },
  })
  expect(copyComposerPastes(text, 4, 14, [paste])).toBeUndefined()
  expect(copyComposerPastes(text, 3, 13, [paste])).toBeUndefined()
  expect(
    copyComposerPastes('~' + text, 1, text.length + 1, [{ ...paste, start: 4, end: 15 }]),
  ).toEqual(clip)
})

test('paste replaces a selection with fresh identities, keeps categories and parses only trailing submit words', () => {
  const value = 'log bo📁note Bo.'
  const ranges = [
    { start: 0, end: 6, revision: 'first' },
    { start: 8, end: 12, revision: 'next', category: 'Wireframe feedback' },
  ]
  const copy = copyComposerPastes(value, 0, value.length, ranges)!
  const restored = pasteComposerPastes(copy.fallback, copy.metadata, copy.checksum, 'bo')!
  expect(restored.text).toBe('log bo📁note')
  expect(restored.submit).toBe(true)
  const previous = [
    { start: 0, end: 1, revision: 'a' },
    { start: 1, end: 2, revision: 'b' },
    { start: 2, end: 3, revision: 'c' },
  ]
  const next = splicePastes(previous, 1, 2, 13, restored.pastes)
  expect(next.map((p) => [p.start, p.end])).toEqual([
    [0, 1],
    [1, 7],
    [9, 13],
    [13, 14],
  ])
  expect(next.map((p) => p.revision)).toEqual(['a', expect.any(String), expect.any(String), 'c'])
  expect(new Set([...ranges, ...restored.pastes].map((p) => p.revision)).size).toBe(4)
  expect(
    prepareComposerSubmission(restored.text, [], restored.pastes).annotations?.atoms?.[1].label,
  ).toBe('Wireframe feedback')
  const single = copyComposerPastes(value, 0, 6, ranges)!
  expect(pasteComposerPastes(single.fallback, single.metadata, single.checksum, 'bo')?.submit).toBe(
    false,
  )
})

test('stale, malformed, unsupported and hidden paste content falls back to ordinary text', () => {
  const { fallback, metadata, checksum } = clip
  for (const raw of [
    '{',
    'null',
    metadata.replace('chips":1', 'chips":2'),
    metadata.replace('[[5', '[[3'),
    metadata.replace('PastedText', 'SessionRef'),
    metadata.replace('hello', 'mismatch'),
    metadata.replace('"text":"hello', '"text":"hidden'),
  ])
    expect(pasteComposerPastes(fallback, raw, checksum, null)).toBeUndefined()
  expect(pasteComposerPastes(fallback, metadata, new ArrayBuffer(7), null)).toBeUndefined()
  expect(pasteComposerPastes(fallback, metadata, clipboardChecksum('other'), null)).toBeUndefined()
})
