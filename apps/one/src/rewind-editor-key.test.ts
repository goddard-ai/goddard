import { expect, test } from 'bun:test'
import { rewindEditorKey } from './rewind-editor-key'

const enter = { key: 'Enter', shiftKey: false, altKey: false, ctrlKey: false, metaKey: false }
const escape = { ...enter, key: 'Escape' }

test('both desktop submission shortcuts resubmit an edited turn', () => {
  expect(rewindEditorKey(enter, false)).toBe('submit')
  expect(rewindEditorKey({ ...enter, metaKey: true }, false)).toBe('submit')
})

test('line breaks and input method composition stay with the native field', () => {
  for (const modifier of ['shiftKey', 'altKey', 'ctrlKey']) {
    expect(rewindEditorKey({ ...enter, [modifier]: true }, false)).toBeUndefined()
  }
  for (const key of [enter, { ...enter, metaKey: true }, escape])
    expect(rewindEditorKey(key, true)).toBeUndefined()
})

test('only plain Escape cancels the editor', () => {
  expect(rewindEditorKey(escape, false)).toBe('cancel')
  for (const modifier of ['shiftKey', 'altKey', 'ctrlKey', 'metaKey'])
    expect(rewindEditorKey({ ...escape, [modifier]: true }, false)).toBeUndefined()
  expect(rewindEditorKey({ ...enter, key: 'Tab' }, false)).toBeUndefined()
})
