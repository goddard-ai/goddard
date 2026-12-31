import { expect, test } from 'bun:test'
import { atomPayloadContent } from '@waku/client'
import { prepareComposerSubmission } from './composer-submission'
import { newTask, prepareNewTask } from './new-task'
import { queuedFollowUpEditText } from './queued-follow-up-edit'
import { sentPasteLinks } from './sent-paste'

const log = 'text\n'.repeat(20)
const large = '界'.repeat(1500)
const range = (start: number, text: string) => ({
  start,
  end: start + text.length,
  revision: 'editor-only',
})
const marker = '\uFFF9Pasted text (20 lines)\uFFFA'

test('first turns and queue edits carry GPUI labels, payloads and no editor revisions', () => {
  const prefix = '📁 Read '
  const next = ' and '
  const draft = prefix + log + next + large
  const submission = prepareComposerSubmission(
    draft,
    [],
    [range(prefix.length, log), range(draft.length - large.length, large)],
  )
  const message = prepareNewTask(newTask('project'), submission.text, [], submission.annotations)
    .task.messages[0]
  const expanded = prefix + log.trim() + next + large
  expect(message.content).toBe(expanded)
  expect(message.display_content).toBe(prefix + marker + next + '\uFFF9Pasted text\uFFFA')
  expect(message.atoms).toEqual([
    { label: 'Pasted text (20 lines)', payload: log.trim() },
    { label: 'Pasted text', payload: large },
  ])
  expect(JSON.stringify(message)).not.toContain('editor-only')
  expect(queuedFollowUpEditText(message)).toBe(expanded)
  expect(atomPayloadContent(message.display_content!, message.atoms)).toBe(expanded)
  expect(sentPasteLinks(message.id, message.display_content!, message.atoms)?.targets.size).toBe(2)
})

test('an annotated paste retains the original draft and keeps annotation provenance outside the display', () => {
  const quotes = [
    {
      id: 1,
      message_id: 'message',
      spans: [{ row: 'row', index: 0, start: 0, end: 5, text: 'quote', block_break: false }],
      comment: 'note',
    },
  ]
  const result = prepareComposerSubmission(log, quotes, [range(0, log)])
  expect(result.annotations?.draft).toEqual({ text: log, annotations: quotes })
  expect(result.annotations?.providerPrefix).toContain('Annotation 1:')
  expect(result.annotations?.bubble).toBe('> quote\n\nnote\n\n' + marker)
  expect(result.text).toBe(log.trim())
})

test('unopenable Markdown, conflicting markup and stale ranges keep the expanded text', () => {
  for (const [before, after] of [
    ['`', '`'],
    ['~~~\n', '\n~~~'],
    ['[', '](https://example.org)'],
    ['!', ''],
    ['\\', ''],
    ['\uFFF9other\uFFFA', ''],
  ]) {
    const text = before + large + after
    expect(prepareComposerSubmission(text, [], [range(before.length, large)])).toEqual({
      text,
      annotations: undefined,
    })
  }
  expect(prepareComposerSubmission('short', [], [range(0, large)]).annotations).toBeUndefined()
  expect(
    prepareComposerSubmission(large, [], [range(0, large), range(1, 'x')]).annotations,
  ).toBeUndefined()
})
