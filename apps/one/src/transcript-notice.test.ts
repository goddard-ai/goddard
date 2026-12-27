import { expect, test } from 'bun:test'
import { noticeLayout, noticeParts } from './transcript-notice'

test('status fallbacks stay in the assistant column and system notices are centered', () => {
  const notice = { type: 'status', kind: 'modelSwitched' } as const
  expect(noticeLayout({ role: 'assistant', notice })).toEqual({
    centered: false,
    status: 'modelSwitched',
  })
  expect(noticeLayout({ role: 'system', notice })).toEqual({
    centered: true,
    status: 'modelSwitched',
  })
  expect(noticeLayout({ role: 'system' })).toEqual({ centered: true })
  expect(
    noticeLayout({
      role: 'system',
      notice: { type: 'providerSwitched', from: 'codex', to: 'claude' },
    })?.centered,
  ).toBe(true)
  expect(noticeLayout({ role: 'assistant' })).toBeNull()
  expect(noticeLayout({ role: 'user', notice })).toBeNull()
  expect(
    noticeLayout({
      role: 'system',
      notice: { type: 'landed', base: 'dev', commits: [], ahead: 0 },
    }),
  ).toBeNull()
})

test('notice text stays literal and bare web links exclude unmatched delimiters', () => {
  const text =
    '**Failed**\nSee https://example.invalid/docs?q=one, then (https://example.invalid/wiki/Rust_(language)). [HTTP://site.invalid/x[y]]!'
  const parts = noticeParts(text)
  expect(parts.map((p) => p.text).join('')).toBe(text)
  expect(parts.filter((p) => p.link).map((p) => p.text)).toEqual([
    'https://example.invalid/docs?q=one',
    'https://example.invalid/wiki/Rust_(language)',
    'HTTP://site.invalid/x[y]',
  ])
})

test('notice links skip non-web schemes, embedded words, and literal delimiters', () => {
  const text =
    'file:///a ssh://host xhttps://bad 你https://bad <https://example.invalid> "https://second.invalid";'
  expect(
    noticeParts(text)
      .filter((p) => p.link)
      .map((p) => p.text),
  ).toEqual(['https://example.invalid', 'https://second.invalid'])
})
