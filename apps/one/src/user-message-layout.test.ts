import { expect, test } from 'bun:test'
import { hasMessageTable } from './transcript-code-blocks'
import { userMessageLayout } from './user-message-layout'

test('the prompt cap includes the hairline, padding, gap and expansion control', () => {
  expect(userMessageLayout(384.5, false)).toEqual({ clipped: false, maxHeight: 384 })
  const capped = userMessageLayout(384.6, false)
  expect(capped.clipped).toBe(true)
  expect(capped.maxHeight! + 2 * (1 + 7) + 4 + 20).toBe(400)
  expect(userMessageLayout(50_000, true)).toEqual({ clipped: false, maxHeight: undefined })
})

test('a prompt that shrinks back into the full viewport loses its expander', () => {
  expect(userMessageLayout(400, false).clipped).toBe(true)
  expect(userMessageLayout(375, false).clipped).toBe(false)
  expect(userMessageLayout(400, false).clipped).toBe(true)
})

test('only rendered tables claim full prompt width, including nested ones', () => {
  const table = 'a | b\n:- | -:\n1 | 2'
  expect(hasMessageTable(table)).toBe(true)
  expect(hasMessageTable('> ' + table.replaceAll('\n', '\n> '))).toBe(true)
  expect(hasMessageTable('- ' + table.replaceAll('\n', '\n  '))).toBe(true)
  expect(hasMessageTable(table + '\n\nA[^1]\n\n[^1]: note')).toBe(true)
  expect(hasMessageTable('~~~\n' + table + '\n~~~')).toBe(false)
  expect(hasMessageTable('command | tool --option')).toBe(false)
  expect(hasMessageTable('Heading\n---')).toBe(false)
})
