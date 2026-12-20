import { expect, test } from 'bun:test'
import { fileFindOptionShortcut } from './file-find-shortcut'

test('file find option shortcuts require Command and Option and ignore composition', () => {
  const event = { key: 'C', metaKey: true, altKey: true, ctrlKey: false, isComposing: false }
  expect(fileFindOptionShortcut(event)).toBe('case')
  expect(fileFindOptionShortcut({ ...event, key: 'w' })).toBe('word')
  expect(fileFindOptionShortcut({ ...event, key: 'r' })).toBe('regex')
  expect(fileFindOptionShortcut({ ...event, metaKey: false })).toBeNull()
  expect(fileFindOptionShortcut({ ...event, altKey: false })).toBeNull()
  expect(fileFindOptionShortcut({ ...event, ctrlKey: true })).toBeNull()
  expect(fileFindOptionShortcut({ ...event, isComposing: true })).toBeNull()
  expect(fileFindOptionShortcut({ ...event, key: 'x' })).toBeNull()
})
