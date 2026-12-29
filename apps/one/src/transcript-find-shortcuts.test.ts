import { expect, test } from 'bun:test'
import { transcriptFindShortcuts } from './transcript-find-shortcuts'

const find = { key: 'f', metaKey: true, ctrlKey: false, altKey: false, shiftKey: false }
const next = { ...find, key: 'g' }

test('workspace Find leaves navigation to other surfaces until a transcript search opens', () => {
  const { match } = transcriptFindShortcuts()
  expect(match(find, false)).toBe('find')
  expect(match(next, false)).toBeNull()
  expect(match({ ...next, shiftKey: true }, false)).toBeNull()
  expect(match({ ...next, repeat: true }, true)).toBe('find-next')
  expect(match({ ...next, shiftKey: true }, true)).toBe('find-previous')
  expect(match({ ...next, isComposing: true }, true)).toBeNull()
  expect(match({ ...next, defaultPrevented: true }, true)).toBeNull()
  expect(match({ ...find, altKey: true }, true)).toBeNull()
})

test('transcript Find honours saved chords and drops partial sequences on blur and close', () => {
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        { command_id: 'find.open', operation: 'unbind' },
        {
          command_id: 'find.next',
          operation: 'replace',
          context: 'Workspace',
          sequence: [
            ['secondary', 'k'],
            ['secondary', 'n'],
          ],
        },
      ],
    }),
  ).buffer
  const { match, reset } = transcriptFindShortcuts(bytes)
  const start = { ...find, key: 'k' }
  const end = { ...find, key: 'n' }
  expect(match(find, false)).toBeNull()
  expect(match(next, true)).toBeNull()
  expect(match(start, false)).toBeNull()
  expect(match(start, true)).toBe('prefix')
  expect(match(end, false)).toBeNull()
  expect(match(start, true)).toBe('prefix')
  reset()
  expect(match(end, true)).toBeNull()
  expect(match(start, true)).toBe('prefix')
  expect(match(end, true)).toBe('find-next')
})
