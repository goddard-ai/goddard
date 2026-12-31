import { expect, test } from 'bun:test'
import { sentPasteLinks } from './sent-paste'

const paste = { label: 'Pasted text (23 lines)', payload: 'private\n[link](https://example.org)' }
const span = (label: string) => '\uFFF9' + label + '\uFFFA'
const marker = span(paste.label)

test('only pasted atoms link to their original payload, keeping repeated labels distinct', () => {
  const task = span('\uFE00'.repeat(32) + 'Task')
  const ref = span('\uFFFB\uFE01File')
  const linked = sentPasteLinks('message', '😀 ' + task + ' ' + marker + ' ' + ref + ' ' + marker, [
    { label: 'Task', payload: 'session' },
    paste,
    { label: 'File', payload: 'path' },
    { ...paste, payload: 'second' },
  ])
  expect(linked?.markdown).toBe(
    '😀 Task [Pasted text (23 lines)](goddard-paste:1) File [Pasted text (23 lines)](goddard-paste:3)',
  )
  expect([...linked!.targets.values()]).toEqual([
    { messageId: 'message', index: 1, text: paste.payload },
    { messageId: 'message', index: 3, text: 'second' },
  ])
})

test('literal code and existing links do not acquire nested links or shift subsequent atoms', () => {
  const source =
    '`' +
    marker +
    '` [' +
    marker +
    '](https://example.org)\n\n~~~\n' +
    marker +
    '\n~~~\n\n' +
    marker
  const linked = sentPasteLinks('m', source, Array(4).fill(paste))
  expect([...linked!.targets.keys()]).toEqual(['goddard-paste:3'])
  expect(linked?.markdown).toStartWith(
    '`' + paste.label + '` [' + paste.label + '](https://example.org)',
  )
})

test('unknown, missing, malformed and conflicting spans remain plain', () => {
  expect(sentPasteLinks('m', marker, [])).toBeUndefined()
  expect(sentPasteLinks('m', marker, [{ ...paste, label: 'other' }])).toBeUndefined()
  expect(sentPasteLinks('m', marker, [{ ...paste, session_id: 'task' }])).toBeUndefined()
  expect(sentPasteLinks('m', marker.slice(0, -1), [paste])).toBeUndefined()
  expect(sentPasteLinks('m', '[fake](goddard-paste:0) ' + marker, [paste])).toBeUndefined()
})

test('category labels keep escaped punctuation literal', () => {
  const linked = sentPasteLinks('m', span('Logs \\[prod\\]'), [
    { label: 'Logs [prod]', payload: 'text' },
  ])
  expect(linked?.markdown).toBe('[Logs \\[prod\\]](goddard-paste:0)')
})
