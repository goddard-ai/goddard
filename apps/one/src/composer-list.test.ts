import { expect, test } from 'bun:test'
import {
  composerListEdit,
  composerListKey,
  composerSubmitAction,
  draftListEdit,
} from './composer-list'

function edit(text: string, action: Parameters<typeof composerListEdit>[2] = 'newline') {
  const cursor = text.indexOf('|')
  const result = composerListEdit(text.replace('|', ''), cursor, action)
  if (!result) return null
  return result.value.slice(0, result.cursor) + '|' + result.value.slice(result.cursor)
}

test('composer newline modifiers leave Enter and the platform send shortcut alone', () => {
  const enter = { key: 'Enter', metaKey: false, ctrlKey: false, shiftKey: false, altKey: false }
  expect(composerListKey(enter, true)).toBeNull()
  expect(composerListKey({ ...enter, metaKey: true }, true)).toBeNull()
  expect(composerListKey({ ...enter, ctrlKey: true }, true)).toBe('newline')
  expect(composerListKey({ ...enter, ctrlKey: true }, false)).toBeNull()
  expect(composerListKey({ ...enter, shiftKey: true }, true)).toBe('newline')
  expect(composerListKey({ ...enter, altKey: true }, true)).toBe('newline')
  expect(composerListKey({ ...enter, key: 'Backspace', altKey: true }, true)).toBeNull()
  expect(composerListKey({ ...enter, key: 'Tab', shiftKey: true }, true)).toBe('outdent')
})

test('splitting a list preserves depth, bullet and UTF-16 caret while resetting the checkbox', () => {
  expect(edit('  * [X] 🙂ab|cd')).toBe('  * [X] 🙂ab\n  * [ ] |cd')
  expect(edit('+ x|')).toBe('+ x\n+ |')
  expect(edit('007) [x] done|')).toBe('007) [x] done\n8) [ ] |')
  expect(edit('- [x]word|')).toBe('- [x]word\n- |')
  for (const plain of ['1234567890. x|', '-word|', '1.| x', '  - [| ] text', '> x|', 'text|'])
    expect(edit(plain)).toBeNull()
})

test('ordered list insertion renumbers siblings across nested markers but stops at a break', () => {
  expect(edit('9. left|right\n   - child\n10)   two\n41. three\n\n5. next')).toBe(
    '9. left\n10. |right\n   - child\n11)   two\n12. three\n\n5. next',
  )
  expect(edit('  1. one|\n  - end\n  2. untouched')).toBe(
    '  1. one\n  2. |\n  - end\n  2. untouched',
  )
})

test('newline exits a marker-only line and Backspace removes it and repairs numbering', () => {
  expect(edit('before\n  - [ ] |\nafter')).toBe('before\n|\nafter')
  expect(edit('1. one\n2. |\n   * child\n3. three', 'backspace')).toBe(
    '1. one|\n   * child\n2. three',
  )
  expect(edit('1) |\n2) two', 'backspace')).toBe('|1) two')
  expect(edit('before\n+ |', 'backspace')).toBe('before|')
  expect(edit('- text|', 'backspace')).toBeNull()
})

test('Tab nests later bullets across continuation text and consumes the first bullet unchanged', () => {
  const text = '- first\n  continued\n- se|cond\n- third'
  const nested = '- first\n  continued\n  - se|cond\n- third'
  expect(edit(text, 'indent')).toBe(nested)
  expect(edit(nested, 'outdent')).toBe(text)
  expect(edit('- first\n | - second', 'outdent')).toBe('- first\n|- second')
  for (const first of ['- fi|rst', '- parent\n\n* fi|rst', '1. ordered\n+ fi|rst'])
    expect(edit(first, 'indent')).toBe(first)
  expect(edit('1. one|', 'indent')).toBeNull()
})

test('the swapped Enter shortcut steers the oldest follow-up only for a truly empty draft', () => {
  const enter = { metaKey: false, ctrlKey: false }
  const command = { ...enter, metaKey: true }
  expect(composerSubmitAction(enter, false)).toBe('send')
  expect(composerSubmitAction(command, false, { text: '  ' })).toBe('oldest')
  expect(composerSubmitAction({ ...enter, ctrlKey: true }, false)).toBe('oldest')
  expect(composerSubmitAction(enter, true)).toBe('oldest')
  expect(composerSubmitAction(command, true)).toBe('send')
  for (const draft of [{ text: 'message' }, { attachments: [{}] }, { annotations: [{}] }]) {
    expect(composerSubmitAction(enter, true, draft)).toBe('steer')
    expect(composerSubmitAction(command, false, draft)).toBe('steer')
  }
})

test('list edits preserve hidden lines and paste revisions across sibling renumbering', () => {
  const a = 'line\n91. hidden'
  const b = 'line\n92. hidden'
  const text = '8. ' + a + '\n9. ' + b + '\n10. tail'
  const first = { start: 3, end: 3 + a.length, revision: 'a' }
  const second = { start: text.indexOf(b), end: text.indexOf(b) + b.length, revision: 'b' }
  const pastes = [first, second]
  const edited = draftListEdit(text, first.end, 'newline', pastes)!
  expect(edited.value).toBe('8. ' + a + '\n9. \n10. ' + b + '\n11. tail')
  expect(edited.cursor).toBe(first.end + 4)
  expect(edited.pastes).toEqual([
    first,
    { ...second, start: second.start + 5, end: second.end + 5 },
  ])
  expect(draftListEdit(text, first.end - 1, 'newline', pastes)).toBeNull()
  expect(draftListEdit(a, a.length, 'newline', [{ ...first, start: 0, end: a.length }])).toBeNull()
})
