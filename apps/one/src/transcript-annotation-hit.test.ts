import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { saveTranscriptPassage } from './plan-annotation-edit'
import { annotationQuote } from './annotation-submission'
import { selectedPassage, type TranscriptSelection } from './transcript-annotation'
import { pressedTranscriptPassage } from './transcript-annotation-hit'

const task = { id: 'local', incognito: true }
async function fixture() {
  const store = createComposerDraftStore({
    request: async () => ({
      type: 'settings',
      settings: { composer_drafts_experiment_enabled: false },
    }),
  } as unknown as WakuClient)
  await store.load()
  const text = '😀 one and one'
  const row = { textContent: text, getAttribute: () => 'assistant' }
  const node = { nodeType: 3, textContent: text, parentElement: { closest: () => row } }
  const owner = {
    contains: (value: unknown) => value === row || value === node,
  } as unknown as HTMLElement
  const selection = {
    anchorNode: node,
    focusNode: node,
    rangeCount: 1,
    isCollapsed: false,
    anchorOffset: text.length,
    focusOffset: text.length - 3,
    toString: () => 'one',
  } as unknown as TranscriptSelection
  const passage = selectedPassage(selection, owner)!
  function press(at: number, session = task.id) {
    return pressedTranscriptPassage(
      { store, session },
      { ...selection, isCollapsed: true, anchorOffset: at, focusOffset: at },
      owner,
    )
  }
  return { store, passage, press, row, selection, owner }
}

test('a backwards selection snapshots the exact UTF-8 range and clicking the other occurrence does nothing', async () => {
  const { store, passage, press } = await fixture()
  await saveTranscriptPassage(store, task, passage, 'original')
  const pin = store.drafts.local!.draft.annotations![0]!
  expect(pin.spans[0]).toMatchObject({ text: '😀 one and one', start: 13, end: 16 })
  expect(annotationQuote({ ...pin, spans: [...pin.spans] })).toBe('one')
  expect(press(4)).toBeNull()
  expect(press(12, 'remote')).toBeNull()
  const edit = press(12)!
  expect(edit.editing?.comment).toBe('original')
  await saveTranscriptPassage(store, task, edit, 'updated')
  expect(press(12)?.editing?.comment).toBe('updated')
  expect(() => saveTranscriptPassage(store, task, edit, null)).toThrow('draft changed')
  await saveTranscriptPassage(store, task, press(12)!, null)
  expect(press(12)).toBeNull()
})

test('ambiguous legacy quotes, other messages, duplicated nodes and drags cannot reopen a pin', async () => {
  const { store, passage, press, row, selection, owner } = await fixture()
  await saveTranscriptPassage(store, task, { messageId: passage.messageId, text: 'one' }, 'legacy')
  expect(press(12)).toBeNull()
  await saveTranscriptPassage(store, task, { ...passage, messageId: 'other' }, 'other')
  expect(press(12)).toBeNull()
  await saveTranscriptPassage(store, task, passage, 'current')
  expect(pressedTranscriptPassage({ store, session: task.id }, selection, owner)).toBeNull()
  row.textContent += row.textContent
  expect(press(12)).toBeNull()
})

test('Option-click selects a logical line with UTF-8 offsets and prioritizes existing pins', async () => {
  const { store, row, selection, owner } = await fixture()
  const value = '😀\n  second café\n\nlast'
  row.textContent = value
  const node = selection.anchorNode!
  node.textContent = value
  function press(at: number, option = true) {
    return pressedTranscriptPassage(
      { store, session: task.id },
      {
        ...selection,
        anchorNode: node,
        focusNode: node,
        anchorOffset: at,
        focusOffset: at,
        isCollapsed: true,
      },
      owner,
      option,
    )
  }
  expect(press(7, false)).toBeNull()
  expect(press(2)?.text).toBe('😀')
  expect(press(value.indexOf('\n\n') + 1)).toBeNull()
  expect(press(value.length)?.text).toBe('last')
  const line = press(7)!
  expect(line.text).toBe('  second café')
  expect(line.span?.start).toBe(5)
  await saveTranscriptPassage(store, task, line, 'comment')
  expect(press(7)?.editing?.comment).toBe('comment')
  expect(press(7, false)?.editing?.comment).toBe('comment')
})
