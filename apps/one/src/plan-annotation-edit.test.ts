import { expect, test } from 'bun:test'
import type { Command, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { planPassage } from './plan-annotation'
import { existingPlanPassage, pressedPlanPassage, savePlanPassage } from './plan-annotation-edit'
import { pinPassage, type TranscriptSelection } from './transcript-annotation'

const task = { id: '11111111-1111-1111-1111-111111111111' }
const path = 'plans/app.md'
const source = '# Plan\n\nFirst line\nSecond line'
const selected = planPassage(task.id, path, source, 'Second')!
async function fixture() {
  const writes: Command[] = []
  const previous = pinPassage([], { messageId: 'm', text: 'prior' }, 'unchanged')
  const pin = pinPassage([previous], selected, 'original')
  // A restored GPUI span includes neighboring text and a nonzero byte offset.
  pin.spans[0] = { ...pin.spans[0]!, text: 'First line\nSecond line', start: 11, end: 17 }
  const client = {
    async request(command: Command) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts')
        return {
          type: 'composerDrafts',
          drafts: { sessions: { [task.id]: { text: 'draft', annotations: [previous, pin] } } },
        }
      writes.push(JSON.parse(JSON.stringify(command)))
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const node = { nodeType: 3, textContent: 'First line\nSecond line' } as Element
  const target = { contains: (child: unknown) => child === node } as unknown as Element
  function press(offset: number, option = false, doc = source) {
    const selection = {
      isCollapsed: true,
      rangeCount: 1,
      anchorNode: node,
      focusNode: node,
      anchorOffset: offset,
    } as TranscriptSelection
    return pressedPlanPassage(store, task.id, path, doc, selection, target, option)
  }
  return { store, press, writes, pin, previous, draft: () => store.drafts[task.id]!.draft }
}

test('reopening a restored plan quote updates only its comment and preserves GPUI spans', async () => {
  const f = await fixture()
  const hit = f.press(13)!
  expect(hit.editing?.comment).toBe('original')
  expect(existingPlanPassage(f.store, selected).editing).toEqual(hit.editing)
  await savePlanPassage(f.store, task, hit, 'updated')
  expect(f.writes).toHaveLength(1)
  expect(f.draft().text).toBe('draft')
  expect(JSON.parse(JSON.stringify(f.draft().annotations))).toEqual([
    f.previous,
    { ...f.pin, comment: 'updated' },
  ])
  expect(f.press(12)?.editing?.comment).toBe('updated')
})

test('leaving a comment unchanged skips the write, removing it retains other pins', async () => {
  const f = await fixture()
  const edit = f.press(13, true)!
  await savePlanPassage(f.store, task, edit, 'original')
  expect(f.writes).toHaveLength(0)
  await savePlanPassage(f.store, task, edit, null)
  expect(f.writes).toHaveLength(1)
  expect(f.draft().annotations?.map((row) => row.id)).toEqual([1])
  expect(f.press(13)).toBeNull()
})

test('a stale editor cannot mutate a newer draft or a different session', async () => {
  const f = await fixture()
  const edit = f.press(13)!
  expect(() => savePlanPassage(f.store, { id: 'other' }, edit, null)).toThrow(
    'planning task changed',
  )
  f.store.edit(task, 'new text')
  expect(() => savePlanPassage(f.store, task, edit, 'changed')).toThrow('draft changed')
  expect(f.writes).toHaveLength(0)
  expect(f.draft().annotations?.[1]?.comment).toBe('original')
})

test('Option-click uses the pressed text line only when no live annotation was hit', async () => {
  const f = await fixture()
  expect(f.press(2)).toBeNull()
  expect(f.press(2, true)?.text).toBe('First line')
  expect(f.press(13, true)?.editing?.id).toBe(2)
  expect(f.press(13, false, 'before\n\n' + source)).toBeNull()
  expect(f.press(200, true)).toBeNull()
  f.store.beginSend(task.id)
  expect(() => savePlanPassage(f.store, task, f.press(13)!, null)).toThrow('finish sending')
})
