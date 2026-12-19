import { expect, test } from 'bun:test'
import type { ComposerDraftAnnotation } from '@waku/client'
import { annotationQuote, prepareAnnotationSubmission } from './annotation-submission'

const span = (
  text: string,
  start = 0,
  end = new TextEncoder().encode(text).length,
  block_break = false,
) => ({ row: 'row', index: 0, start, end, text, block_break })
const annotation = (id: number, text: string, comment = ''): ComposerDraftAnnotation => ({
  id,
  message_id: '00000000-0000-0000-0000-000000000009',
  spans: [span(text)],
  comment,
})

test('constructs desktop provider, bubble and human text in annotation creation order', () => {
  const result = prepareAnnotationSubmission(
    [annotation(2, 'second\npassage'), annotation(1, 'first passage', ' note ')],
    'fix this',
  )
  expect(result.providerPrefix).toBe(
    'Annotation 1:\n> first passage\n\nComment: note\n\nAnnotation 2:\n> second\n> passage\n\nComment: \n\nWhen responding, refer to the annotations above by their label (e.g. "Annotation 1") when appropriate.\n\n',
  )
  expect(result.bubble).toBe('> first passage\n\nnote\n\n> second\n> passage\n\nfix this')
  expect(result.human).toBe('fix this')
  expect(prepareAnnotationSubmission([annotation(1, 'passage', ' note ')], '').human).toBe('note')
  expect(prepareAnnotationSubmission([], 'plain').providerPrefix).toBe('')
})

test('quotes UTF-8 byte ranges and paragraph boundaries without corrupting text', () => {
  const item = annotation(1, 'x café!')
  item.spans = [span('x café!', 2, 7), span('next', 0, 4, true)]
  expect(annotationQuote(item)).toBe('café\n\nnext')
  item.spans = [span('café', 0, 4)]
  expect(() => annotationQuote(item)).toThrow('invalid text range')
  item.spans = [span('café', 4, 4)]
  expect(() => annotationQuote(item)).toThrow('invalid text range')
})

test('preserves file markers and earlier chat provenance', () => {
  const file = annotation(2, 'run();', 'note')
  file.file = { path: 'src/main.rs', start: 5, end: 11, start_line: 9, end_line: 9 }
  const history = annotation(1, 'first\r\nsecond\r\n', 'check')
  history.history = { session_id: '00000000-0000-0000-0000-000000000007', turn: 3 }
  const result = prepareAnnotationSubmission([file, history], '')
  expect(result.providerPrefix).toContain(
    '> first\n> second\n\nComment: check\nSource: an earlier Boss chat — session 00000000-0000-0000-0000-000000000007, message 00000000-0000-0000-0000-000000000009. To pull the original turn, run `goddard-agent read 00000000-0000-0000-0000-000000000007 --turn 3`.',
  )
  expect(result.providerPrefix).toContain(
    '> @src/main.rs\n> [Selected line 9]\n> ```\n> run();\n> ```\n\nComment: note',
  )
  expect(result.human).toBe('check\nnote')
  expect(prepareAnnotationSubmission([file], '').human).toBe('note')
  file.comment = ''
  expect(prepareAnnotationSubmission([file], '').human).toBe('@src/main.rs')
})

test('rejects unsupported or invalid annotations without constructing a partial submission', () => {
  const invalid = annotation(1, 'test')
  invalid.spans = []
  expect(() => prepareAnnotationSubmission([invalid], 'text')).toThrow('cannot be sent')
  invalid.spans = [span('test')]
  invalid.history = { session_id: 'invalid' }
  expect(() => prepareAnnotationSubmission([invalid], 'text')).toThrow('invalid history')
})
