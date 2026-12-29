import { expect, test } from 'bun:test'
import { fileFindShortcuts } from './file-find-shortcut'

const plain = { key: 'Enter', metaKey: false, ctrlKey: false, altKey: false, shiftKey: false }
const command = { ...plain, metaKey: true }
const option = { ...command, altKey: true }

test('file find option shortcuts require Command and Option and ignore composition', () => {
  const { match } = fileFindShortcuts()
  const event = { ...option, key: 'C' }
  for (const surface of ['query', 'replacement', 'editor'] as const) {
    expect(match(event, surface)).toBe('case')
    expect(match({ ...event, key: 'w' }, surface)).toBe('word')
    expect(match({ ...event, key: 'r' }, surface)).toBe('regex')
    expect(match({ ...event, key: 'Dead', code: 'KeyR' }, surface)).toBe('regex')
    for (const patch of [
      { metaKey: false },
      { altKey: false },
      { ctrlKey: true },
      { shiftKey: true },
      { isComposing: true },
      { defaultPrevented: true },
      { key: 'x' },
    ])
      expect(match({ ...event, ...patch }, surface)).toBeNull()
  }
  expect(match(event, 'closed')).toBeNull()
})

test('editor opens Find and Replace and routes movement only with a mounted bar', () => {
  const { match } = fileFindShortcuts()
  expect(match({ ...command, key: 'f' }, 'closed')).toBe('find')
  expect(match({ ...option, key: 'f' }, 'closed')).toBe('replace')
  expect(match({ ...command, key: 'g' }, 'closed')).toBeNull()
  expect(match({ ...command, key: 'g' }, 'editor')).toBe('find-next')
  expect(match({ ...command, key: 'g', shiftKey: true }, 'editor')).toBe('find-previous')
  expect(match({ ...plain, key: 'Escape' }, 'editor')).toBe('close')
  expect(match({ ...plain, key: 'Escape' }, 'closed')).toBeNull()
})

test('only plain Enter in the replacement input replaces one, and Replace All is scoped to the bar', () => {
  const { match } = fileFindShortcuts()
  expect(match(plain, 'replacement')).toBe('replace-one')
  expect(match(plain, 'query')).toBe('find-next')
  expect(match(plain, 'button')).toBeNull()
  expect(match({ ...plain, shiftKey: true }, 'replacement')).toBe('find-previous')
  expect(match(command, 'replacement')).toBeNull()
  expect(match(option, 'replacement')).toBe('replace-all')
  expect(match(option, 'query')).toBe('replace-all')
  expect(match(option, 'editor')).toBeNull()
  for (const key of [plain, option]) {
    expect(match({ ...key, repeat: true }, 'replacement')).toBe('prefix')
    expect(match({ ...key, isComposing: true }, 'replacement')).toBeNull()
    expect(match({ ...key, defaultPrevented: true }, 'replacement')).toBeNull()
  }
})

test('saved file bindings respect contexts, cancellation, and conflicting replacements', () => {
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      overrides: [
        { command_id: 'find.close', context: 'FileEditorPane', operation: 'unbind' },
        {
          command_id: 'find.open_replace',
          context: 'Workspace',
          operation: 'replace',
          sequence: [['ctrl', 'h']],
        },
        {
          command_id: 'find.replace_all',
          context: 'FindBar',
          operation: 'replace',
          sequence: [
            ['ctrl', 'k'],
            ['ctrl', 'r'],
          ],
        },
        {
          command_id: 'find.whole_word',
          context: 'FileEditorPane',
          operation: 'add',
          sequence: [['secondary', 'g']],
        },
      ],
    }),
  ).buffer
  const { match, reset } = fileFindShortcuts(bytes)
  const ctrl = { ...plain, ctrlKey: true }
  const start = { ...ctrl, key: 'k' }
  const end = { ...ctrl, key: 'r' }
  expect(match({ ...plain, key: 'Escape' }, 'editor')).toBeNull()
  expect(match({ ...plain, key: 'Escape' }, 'query')).toBe('close')
  expect(match({ ...option, key: 'f' }, 'closed')).toBeNull()
  expect(match({ ...ctrl, key: 'h' }, 'closed')).toBe('replace')
  expect(match({ ...command, key: 'g' }, 'editor')).toBe('prefix')
  expect(match(option, 'replacement')).toBeNull()
  expect(match(start, 'replacement')).toBe('prefix')
  reset()
  expect(match(end, 'replacement')).toBeNull()
  expect(match(start, 'query')).toBe('prefix')
  expect(match(end, 'editor')).toBeNull()
  expect(match(start, 'replacement')).toBe('prefix')
  expect(match(end, 'replacement')).toBe('replace-all')
})
