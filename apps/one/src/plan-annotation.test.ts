import { expect, test } from 'bun:test'
import type { Command, WakuClient } from '@waku/client'
import { planPassage, planSelection } from './plan-annotation'
import { appendPassageToDraft, pinPassage, type TranscriptSelection } from './transcript-annotation'
import { prepareAnnotationSubmission } from './annotation-submission'
import { createComposerDraftStore } from './composer-draft-store'

const session = '11111111-1111-1111-1111-111111111111'
const path = 'plans/design.md'

test('selected plan text keeps UTF-8 file bytes, original lines, session and desktop row identity', () => {
  const source = '# Café\n\nReview 😀 here\nnext item'
  const text = '😀 here\nnext'
  const passage = planPassage(session, path, source, text)!
  const annotation = pinPassage([], passage, 'why?')
  expect(annotation.message_id).toBe('00000000-0000-0000-0000-000000000000')
  expect(annotation.file).toEqual({
    path,
    start: 16,
    end: 30,
    start_line: 3,
    end_line: 4,
    source: text,
    plan_session: session,
  })
  expect(annotation.spans[0]).toMatchObject({
    row: 'plan-preview-' + session,
    index: 65536,
    text,
    start: 0,
    end: 14,
  })
  const sent = prepareAnnotationSubmission([annotation], 'Please check')
  expect(sent.providerPrefix).toContain(
    '@plans/design.md\n> [Selected lines 3-4]\n> ```\n> 😀 here\n> next',
  )
  expect(sent.bubble).toContain('why?')
})

test('formatted selections preserve painted text and use block lines when no literal source matches', () => {
  const source = '# Intro\n\nA **bold** [link](relative.md)\n\nSecond paragraph'
  const text = 'bold link\n\nSecond'
  const passage = planPassage(session, path, source, text)!
  expect(passage.file).toEqual({
    path,
    start: 0,
    end: 0,
    start_line: 3,
    end_line: 5,
    plan_session: session,
  })
  expect(passage.text).toBe(text)
  expect(planPassage(session, path, source, 'relative.md')).toBeNull()
  expect(planPassage(session, path, source, ' ')).toBeNull()
})

test('duplicate quotes need unique surrounding text to disambiguate the source block', () => {
  const source = 'First example\n\nSecond example'
  expect(planPassage(session, path, source, 'example')).toBeNull()
  expect(planPassage(session, path, source, 'example', 'Second example')?.file?.start_line).toBe(3)
  expect(planPassage(session, path, source, 'example', 'other example')).toBeNull()
})

test('selection endpoints must both belong to the plan panel', () => {
  const node = { textContent: 'text here' } as Element
  const owner = { contains: (value: unknown) => value === node } as unknown as Element
  const selection = {
    anchorNode: node,
    focusNode: node,
    rangeCount: 1,
    isCollapsed: false,
    toString: () => 'here',
    removeAllRanges() {},
  } as TranscriptSelection
  expect(planSelection(selection, owner)).toEqual({ text: 'here', context: 'text here' })
  expect(planSelection({ ...selection, focusNode: {} as Element }, owner)).toBeNull()
  expect(planSelection({ ...selection, isCollapsed: true }, owner)).toBeNull()
})

test('plan annotations are staged only on their owning draft and preserve previous quotes', async () => {
  const calls: Command[] = []
  const client = {
    async request(command: Command) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      calls.push(JSON.parse(JSON.stringify(command)))
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = { id: session }
  store.edit(task, 'Review')
  const passage = planPassage(session, path, '# Plan', 'Plan')!
  expect(() => appendPassageToDraft(store, { id: 'other' }, passage, '')).toThrow(
    'planning task changed',
  )
  expect(() =>
    appendPassageToDraft(store, { ...task, draftProjectId: 'project' }, passage, ''),
  ).toThrow('planning task changed')
  expect(calls).toHaveLength(0)
  await appendPassageToDraft(store, task, { messageId: 'm', text: 'previous' }, '')
  await appendPassageToDraft(store, task, passage, 'comment')
  const draft = store.drafts[session]?.draft
  expect(draft?.text).toBe('Review')
  expect(draft?.annotations?.map((row) => row.id)).toEqual([1, 2])
  expect(calls.at(-1)).toMatchObject({
    type: 'applyComposerDraftChanges',
    changes: [
      {
        target: { type: 'session', sessionId: session },
        draft: {
          annotations: [
            { message_id: 'm' },
            { comment: 'comment', file: { plan_session: session, path } },
          ],
        },
      },
    ],
  })
})
