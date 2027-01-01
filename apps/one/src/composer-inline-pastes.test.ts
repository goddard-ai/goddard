import { expect, test } from 'bun:test'
import { createComposerEditHistory, wrapComposerSelection } from './composer-edit-history'
import { editedPastes, replaceInlinePaste, splicePastes } from './composer-inline-pastes'
import { composerPasteEdit } from './composer-paste'

test('normalized medium paste replaces a selection without putting a marker in the text', () => {
  const field = { value: '😀old!', selectionStart: 2, selectionEnd: 5 }
  const paste = composerPasteEdit('abc\r\n'.repeat(20), null, field)
  expect(paste).toEqual({
    kind: 'insert',
    value: '😀' + 'abc\n'.repeat(20) + '!',
    cursor: 82,
    fold: true,
    submit: false,
  })
  expect(composerPasteEdit('\n'.repeat(20), null, field)).toEqual({ kind: 'native' })
})

test('an edit inside a paste retires only that paste, even with adjacent identical blocks', () => {
  const first = splicePastes([], 0, 0, 3, true)
  const both = splicePastes(first, 3, 3, 6, true)
  expect(both[0].revision).not.toBe(both[1].revision)
  expect(editedPastes(both, 'xxxxxx', 'xxxxxxx', 1)).toEqual([
    { ...both[0], start: 1, end: 4 },
    { ...both[1], start: 4, end: 7 },
  ])
  expect(editedPastes(both, 'xxxxxx', 'xxxxxxx', 4)).toEqual([
    both[0],
    { ...both[1], start: 4, end: 7 },
  ])
  expect(editedPastes(both, 'xxxxxx', 'xxxxx', 2)).toEqual([{ ...both[1], start: 2, end: 5 }])
  expect(editedPastes(both, 'xxxxxx', 'xxxxxx!')).toEqual(both)
  expect(editedPastes(both, 'xxxxxx', 'xx!xx')).toEqual([])
  const replaced = splicePastes(both, 0, 3, 3, true)
  expect(replaced[0].revision).not.toBe(first[0].revision)
  expect(replaced[1]).toEqual(both[1])
})

test('wrapping, undo and redo restore the same paste at its original and shifted offsets', () => {
  const pastes = splicePastes([], 2, 2, 5, true)
  const value = '😀abc!'
  const edit = wrapComposerSelection(
    { key: '(', metaKey: false, ctrlKey: false },
    value,
    {
      value,
      selectionStart: 2,
      selectionEnd: 5,
      selectionDirection: 'backward',
    },
    pastes,
  )!
  const history = createComposerEditHistory()
  history.record(1, 2, edit.before, edit.after)
  expect(
    history.move(2, '😀(abc)!', false, (selection) => {
      expect(selection.pastes).toEqual(pastes)
      return 3
    }),
  ).toBe(true)
  expect(
    history.move(3, value, true, (selection) => {
      expect(selection.pastes).toEqual([{ ...pastes[0], start: 3, end: 6 }])
      return 4
    }),
  ).toBe(true)
})

test('editing a moved paste keeps its neighbors and creates a new uncategorized revision', () => {
  const source = { revision: 'paste', text: 'old' }
  const pastes = [
    { start: 0, end: 2, revision: 'emoji' },
    { start: 3, end: 6, revision: 'paste', category: 'Logs' },
    { start: 6, end: 7, revision: 'tail' },
  ]
  const value = '😀 old!'
  const edit = replaceInlinePaste(value, pastes, source, ' x\n🧪 ')!
  expect(edit.value).toBe('😀  x\n🧪 !')
  expect(edit.cursor).toBe(9)
  expect(edit.pastes[1]!.revision).not.toBe('paste')
  expect(edit.pastes).toEqual([
    pastes[0],
    { start: 3, end: 9, revision: edit.pastes[1]!.revision },
    { start: 9, end: 10, revision: 'tail' },
  ])
  expect(replaceInlinePaste(value, pastes, source, 'old')).toBeUndefined()
  expect(replaceInlinePaste(value, pastes, source, ' \n')).toEqual({
    value: '😀 !',
    cursor: 3,
    pastes: [pastes[0], { start: 3, end: 4, revision: 'tail' }],
  })
  expect(replaceInlinePaste(value, [], source, 'delete')).toBeUndefined()
  expect(replaceInlinePaste('😀 new!', pastes, source, '')).toBeUndefined()
})
