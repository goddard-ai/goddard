import { expect, test } from 'bun:test'
import { pastePreview, pastePreviewPosition } from './paste-preview'

test('preview trims Rust whitespace and counts Unicode scalars, not UTF-16 units', () => {
  const block = '🧪'.repeat(200)
  expect(pastePreview(' \n\u0085' + block + '\r\n')).toBe(block)
  expect(pastePreview('  ' + block + ' 🧪')).toBe(block + '…')
  expect(pastePreview('a\n b  ')).toBe('a\n b')
  expect(pastePreview(' \n\t ')).toBe('')
  expect(pastePreview('a'.repeat(199) + 'e\u0301')).toBe('a'.repeat(199) + 'e…')
})

test('preview clears the pointer and flips above near the lower edge', () => {
  const size = { width: 340, height: 100 }
  const screen = { innerWidth: 800, innerHeight: 600 }
  expect(pastePreviewPosition({ x: 100, y: 200 }, size, screen)).toEqual({ left: 102, top: 204 })
  expect(pastePreviewPosition({ x: 789, y: 580 }, size, screen)).toEqual({ left: 452, top: 476 })
})
