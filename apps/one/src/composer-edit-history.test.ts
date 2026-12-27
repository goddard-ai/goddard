import { expect, test } from 'bun:test'
import { createComposerEditHistory, type ComposerSelection } from './composer-edit-history'
import { composerListEdit } from './composer-list'
import { composerPasteEdit } from './composer-paste'

function caret(value: string, start = value.length): ComposerSelection {
  return { value, start, end: start }
}

test('undo and redo preserve list numbering, quote paste selection and caret direction', () => {
  const history = createComposerEditHistory()
  const initial = caret('1. one\n2. two\n> replace', 6)
  const split = composerListEdit(initial.value, initial.start, 'newline')!
  const list = caret(split.value, split.cursor)
  history.record(1, 2, initial, list)

  const selected = {
    value: list.value,
    start: list.value.indexOf('replace'),
    end: list.value.length,
    direction: 'backward',
  }
  const paste = composerPasteEdit('one\ntwo', null, {
    value: selected.value,
    selectionStart: selected.start,
    selectionEnd: selected.end,
    selectionDirection: selected.direction,
  })
  if (paste.kind !== 'insert') throw new Error('Expected a transformed paste')
  const pasted = caret(paste.value, paste.cursor)
  history.record(2, 3, selected, pasted)
  const writes: ComposerSelection[] = []
  const write = (selection: ComposerSelection) => 3 + writes.push(selection)
  expect(history.move(3, pasted.value, false, write)).toBe(true)
  expect(history.move(4, selected.value, false, write)).toBe(true)
  expect(history.move(5, initial.value, true, write)).toBe(true)
  expect(history.move(6, list.value, true, write)).toBe(true)
  expect(writes).toEqual([selected, initial, list, pasted])
})

test('native typing owns undo until it returns to the programmatic edit boundary', () => {
  const history = createComposerEditHistory()
  const before = caret('- item')
  const after = caret('- item\n- ')
  history.record(1, 2, before, after)
  history.nativeEdit(2, 3)
  const unexpected = () => {
    throw new Error('Native history owns this edit')
  }
  expect(history.move(3, after.value + 'next', false, unexpected)).toBe(false)
  history.nativeEdit(3, 4)
  expect(history.move(4, after.value, false, () => 5)).toBe(true)
  history.nativeEdit(5, 6)
  expect(history.move(6, before.value, true, unexpected)).toBe(false)
})

test('a replaced or sent draft cannot recover a prior edit even with identical contents', () => {
  const history = createComposerEditHistory()
  const empty = caret('')
  history.record(1, 2, caret('- '), empty)
  const unexpected = () => {
    throw new Error('Another draft owns this revision')
  }
  expect(history.move(3, '', false, unexpected)).toBe(false)
  history.record(3, 4, empty, caret('prompt'))
  expect(history.move(4, 'prompt', false, () => 5)).toBe(true)
  expect(history.move(6, '', true, unexpected)).toBe(false)
})
