import { expect, test } from 'bun:test'
import { classifyComposerPaste, composerPasteEdit } from './composer-paste'

test('long paste thresholds count normalized line endings and UTF-8 bytes', () => {
  expect(classifyComposerPaste('x\r\n'.repeat(19)).kind).toBe('plain')
  expect(classifyComposerPaste('x\r\n'.repeat(19) + '\r')).toEqual({
    kind: 'collapsed',
    text: 'x\n'.repeat(19) + '\n',
  })
  expect(classifyComposerPaste('🧪'.repeat(1024)).kind).toBe('plain')
  expect(classifyComposerPaste('🧪'.repeat(1024) + 'x').kind).toBe('collapsed')
  expect(classifyComposerPaste('🧪'.repeat(16384)).kind).toBe('collapsed')
  const attachment = classifyComposerPaste('🧪'.repeat(16384) + '\r\n')
  expect(attachment.kind).toBe('attachment')
  if (attachment.kind !== 'attachment') throw new Error('Expected an attachment paste.')
  expect(attachment.bytes.length).toBe(65537)
  expect(new TextDecoder().decode(attachment.bytes)).toBe(attachment.text)
  expect(attachment.text.endsWith('\n')).toBe(true)
})

function field(value: string, selectionStart = value.length, selectionEnd = selectionStart) {
  return { value, selectionStart, selectionEnd }
}

test('multiline paste continues the caret line’s indent and quote depth, including blank lines', () => {
  const before = 'intro\n  > >  😀'
  const inserted = 'one\n  > >\n  > >  two\n  > >'
  expect(composerPasteEdit('one\r\n\rtwo\n', null, field(before + 'tail', before.length))).toEqual({
    kind: 'insert',
    value: before + inserted + 'tail',
    cursor: before.length + inserted.length,
    submit: false,
  })
  for (const input of [field('>> ', 1), field('\t> '), field('plain > '), field('> a\nb')]) {
    expect(composerPasteEdit('one\ntwo', null, input)).toEqual({ kind: 'native' })
  }
})

test('replacing a selection uses the active end for quote continuation', () => {
  const range = field('> first\nsecond', 2, 14)
  expect(composerPasteEdit('a\nb', null, range)).toEqual({ kind: 'native' })
  expect(composerPasteEdit('a\nb', null, { ...range, selectionDirection: 'backward' })).toEqual({
    kind: 'insert', value: '> a\n> b', cursor: 7, submit: false,
  })
})

test('quote continuation precedes the ordinary attachment size check', () => {
  const raw = 'a'.repeat(65534) + '\nb'
  expect(composerPasteEdit(raw, null, field(''))).toEqual({
    kind: 'insert', value: raw, cursor: 65536, submit: false, fold: true,
  })
  const paste = composerPasteEdit(raw, null, field('> '))
  if (paste.kind !== 'attachment') throw new Error('Expected expanded paste attachment')
  expect(new TextDecoder().decode(paste.bytes)).toBe('a'.repeat(65534) + '\n> b')
})

test('marked paste replaces the selection inline even above 64 KiB and marker-only preserves it', () => {
  const input = field('>> replace!', 3, 10)
  const large = '🧪'.repeat(16385)
  const marked = large + '\r\nsecond Bo.'
  const text = '>> ' + large + '\n>> second'
  expect(composerPasteEdit(marked, 'bo', input)).toEqual({
    kind: 'insert', value: text + '!', cursor: text.length, submit: true,
  })
  expect(composerPasteEdit('Bo.', 'bo', input)).toEqual({ kind: 'submit' })
  expect(composerPasteEdit(marked, null, input).kind).toBe('attachment')
  expect(composerPasteEdit('Go bo', null, input)).toEqual({ kind: 'native' })
})
