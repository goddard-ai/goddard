import { expect, test } from 'bun:test'
import { commandTrigger, insertCommand } from './composer-commands'
import { fileMentionTrigger, insertFileMention } from './composer-file-picker-data'
import { insertWorkItemMention, workItemMentionTrigger } from './composer-work-items'
import {
  composerSelection,
  createComposerEditHistory,
  wrapComposerSelection,
  type ComposerSelection,
} from './composer-edit-history'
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

test('picker undo restores the original token and caret without replacing trailing text', () => {
  const completions = [
    {
      token: '@sr',
      replace: (value: string, end: number) =>
        insertFileMention(value, fileMentionTrigger(value, end)!, 'src/entry.ts'),
    },
    {
      token: '#4',
      replace: (value: string, end: number) =>
        insertWorkItemMention(value, workItemMentionTrigger(value, end)!, 42),
    },
    {
      token: '/rv',
      replace: (value: string, end: number) =>
        insertCommand(value, commandTrigger(value, end)!, 'review'),
    },
  ]
  for (const { token, replace } of completions) {
    const history = createComposerEditHistory()
    const prefix = '🌱\n' + token
    const value = prefix + '後'
    const before = composerSelection(value, {
      value,
      selectionStart: prefix.length,
      selectionEnd: prefix.length,
      selectionDirection: 'none',
    })
    const result = replace(value, before.start)
    const after = caret(result.text, result.cursor)
    history.record(1, 2, before, after)
    const writes: ComposerSelection[] = []
    const write = (selection: ComposerSelection) => 2 + writes.push(selection)
    expect(history.move(2, result.text, false, write)).toBe(true)
    expect(history.move(3, value, true, write)).toBe(true)
    expect(writes).toEqual([{ ...caret(value, prefix.length), direction: 'none' }, after])
    expect(writes[1].value.slice(writes[1].start)).toBe('後')
  }
})

test('palette insertion cannot restore a stale field or its selection into a newer draft', () => {
  const field = {
    value: 'previous',
    selectionStart: 1,
    selectionEnd: 5,
    selectionDirection: 'backward',
  }
  expect(composerSelection('new 🌱', field)).toEqual(caret('new 🌱'))
  expect(composerSelection('previous', field)).toEqual({
    value: 'previous',
    start: 1,
    end: 5,
    direction: 'backward',
  })
})

test('either delimiter wraps a multiline selection and preserves UTF-16 offsets and direction', () => {
  const value = 'say 🙂\nword aloud'
  const field = { value, selectionStart: 4, selectionEnd: 11, selectionDirection: 'backward' }
  for (const pair of ['()', '[]', '{}', '""', "''", '``']) {
    for (const key of pair) {
      const wrap = wrapComposerSelection({ key, metaKey: false, ctrlKey: false }, value, field)!
      expect(wrap.before).toEqual({ value, start: 4, end: 11, direction: 'backward' })
      expect(wrap.after).toEqual({
        value: 'say ' + pair[0] + '🙂\nword' + pair[1] + ' aloud',
        start: 5,
        end: 12,
        direction: 'backward',
      })
    }
  }
})

test('nested delimiter edits undo and redo one pair at a time', () => {
  const history = createComposerEditHistory()
  let selection: ComposerSelection = { value: 'foo', start: 0, end: 3 }
  let version = 1
  for (const key of [']', '(']) {
    const wrap = wrapComposerSelection({ key, metaKey: false, ctrlKey: false }, selection.value, {
      value: selection.value,
      selectionStart: selection.start,
      selectionEnd: selection.end,
      selectionDirection: null,
    })!
    selection = wrap.after
    history.record(version, version + 1, wrap.before, wrap.after)
    version++
  }
  const move = (forward: boolean) => {
    expect(
      history.move(version, selection.value, forward, (edit) => {
        selection = edit
        return ++version
      }),
    ).toBe(true)
    expect(selection.value.slice(selection.start, selection.end)).toBe('foo')
    return selection.value
  }
  expect(selection.value).toBe('[(foo)]')
  expect(move(false)).toBe('[foo]')
  expect(move(false)).toBe('foo')
  expect(move(true)).toBe('[foo]')
  expect(move(true)).toBe('[(foo)]')
})

test('plain typing, stale values, empty selections, shortcuts and clipboard delimiters stay native', () => {
  const event = { key: '(', metaKey: false, ctrlKey: false }
  const field = { value: 'foo', selectionStart: 0, selectionEnd: 3, selectionDirection: null }
  for (const change of [
    { key: 'a' },
    { key: '<' },
    { key: '()' },
    { ctrlKey: true },
    { metaKey: true },
  ])
    expect(wrapComposerSelection({ ...event, ...change }, 'foo', field)).toBeNull()
  expect(wrapComposerSelection(event, 'bar', field)).toBeNull()
  expect(wrapComposerSelection(event, 'foo', { ...field, selectionEnd: 0 })).toBeNull()
  expect(composerPasteEdit('(', null, field)).toEqual({ kind: 'native' })
})

test('undo and redo retain typing between a folded paste and final chip deletion', () => {
  const history = createComposerEditHistory()
  const original = caret('😀')
  const chip = { start: 2, end: 6, revision: 'first' }
  const pasted = { ...caret('😀logs'), pastes: [chip] }
  const labeled = { ...chip, category: 'Logs' }
  const typed = { ...caret('😀logs next', 6), pastes: [labeled] }
  const deleted = caret('😀 next', 2)
  history.record(1, 2, original, pasted)
  history.nativeEdit(2, 3)
  history.nativeEdit(3, 4)
  history.nativeEdit(4, 5, { before: typed, after: deleted })

  const writes: ComposerSelection[] = []
  const write = (selection: ComposerSelection) => 5 + writes.push(selection)
  expect(history.move(5, deleted.value, false, write)).toBeTrue()
  expect(history.move(6, typed.value, false, write)).toBeTrue()
  expect(history.move(7, pasted.value, false, write)).toBeTrue()
  expect(history.move(8, original.value, true, write)).toBeTrue()
  expect(history.move(9, pasted.value, true, write)).toBeTrue()
  expect(history.move(10, typed.value, true, write)).toBeTrue()
  const classified = { ...pasted, pastes: [labeled] }
  expect(writes).toEqual([typed, classified, original, classified, typed, deleted])
})

test('moving the selection before cutting the last chip adds no empty typing step', () => {
  const history = createComposerEditHistory()
  const original = caret('')
  const pasted = { ...caret('logs'), pastes: [{ start: 0, end: 4, revision: 'one' }] }
  history.record(1, 2, original, pasted)
  const selected = { ...pasted, start: 0 }
  history.record(2, 3, selected, original)
  const writes: ComposerSelection[] = []
  const write = (selection: ComposerSelection) => 3 + writes.push(selection)
  expect(history.move(3, '', false, write)).toBeTrue()
  expect(history.move(4, 'logs', false, write)).toBeTrue()
  expect(writes).toEqual([selected, original])
})
