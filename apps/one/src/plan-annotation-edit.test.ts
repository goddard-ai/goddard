import { expect, test } from 'bun:test'
import type { Command, WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { markdownPassage, planPassage } from './plan-annotation'
import {
  existingFilePassage,
  pressedFilePassage,
  saveFilePassage,
  existingPlanPassage,
  pressedPlanPassage,
  savePlanPassage,
} from './plan-annotation-edit'
import { selectedFilePassage, pinPassage, type TranscriptSelection } from './transcript-annotation'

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

test('worktree preview and source edit the same pin without touching a matching plan quote', async () => {
  const f = await fixture()
  const owner = { store: f.store, task, current: () => true }
  const preview = markdownPassage(path, source, 'Second')!
  expect(existingFilePassage(owner, preview).editing).toBeUndefined()
  await saveFilePassage(owner, preview, 'file note')
  const start = source.indexOf('Second')
  const field = selectedFilePassage(path, source, start, start + 6)!
  const edit = existingFilePassage(owner, field)
  expect(edit.editing?.comment).toBe('file note')
  await saveFilePassage(owner, edit, 'revised')
  expect(f.draft().annotations).toHaveLength(3)
  expect(f.draft().annotations?.[2]?.spans[0]?.row).toBe('file-preview-' + path)
  const reopened = existingFilePassage(owner, preview)
  expect(reopened.editing?.comment).toBe('revised')
  await saveFilePassage(owner, reopened, null)
  expect(JSON.parse(JSON.stringify(f.draft().annotations))).toEqual([f.previous, f.pin])
  expect(f.draft().text).toBe('draft')
})

test('file edits reject a changed draft, retired checkout and mismatched file range', async () => {
  const f = await fixture()
  const owner = { store: f.store, task, current: () => true }
  const first = selectedFilePassage(path, 'text text', 0, 4)!
  await saveFilePassage(owner, first, 'initial')
  expect(() => saveFilePassage(owner, first, 'duplicate')).toThrow('draft changed')
  const edit = existingFilePassage(owner, first)
  const second = selectedFilePassage(path, 'text text', 5, 9)!
  expect(existingFilePassage(owner, second).editing).toBeUndefined()
  expect(() => saveFilePassage(owner, { ...second, editing: edit.editing }, null)).toThrow(
    'draft changed',
  )
  expect(() => saveFilePassage({ ...owner, current: () => false }, edit, null)).toThrow(
    'task changed',
  )
  expect(() => saveFilePassage(owner, selected, '')).toThrow('task changed')
  await saveFilePassage(owner, edit, 'newer')
  expect(() => saveFilePassage(owner, edit, 'stale')).toThrow('draft changed')
  expect(existingFilePassage(owner, first).editing?.comment).toBe('newer')
})

test('private project draft file comments remain local and separate from task quotes', async () => {
  const f = await fixture()
  const owner = {
    store: f.store,
    task: { ...task, incognito: true, draftProjectId: 'project' },
    current: () => true,
  }
  const quote = markdownPassage(path, source, 'First')!
  await saveFilePassage(owner, quote, 'private')
  const edit = existingFilePassage(owner, quote)
  expect(edit.editing?.comment).toBe('private')
  await saveFilePassage(owner, edit, null)
  expect(existingFilePassage(owner, quote).editing).toBeUndefined()
  expect(f.writes).toHaveLength(0)
  expect(f.draft().annotations).toHaveLength(2)
})

test('worktree Option-click keeps existing file comments ahead of line fallback and ignores plan pins', async () => {
  const f = await fixture()
  const owner = { store: f.store, task, current: () => true }
  const node = { nodeType: 3, textContent: 'First line\nSecond line' } as Element
  const target = { contains: (value: unknown) => value === node } as unknown as Element
  const selection = {
    anchorNode: node,
    focusNode: node,
    anchorOffset: 13,
    isCollapsed: true,
    rangeCount: 1,
  } as TranscriptSelection
  const click = (option: boolean) =>
    pressedFilePassage(owner, path, source, selection, target, option)
  expect(click(false)).toBeNull()
  expect(click(true)).toMatchObject({ text: 'Second line', file: { start_line: 4, end_line: 4 } })
  await saveFilePassage(owner, markdownPassage(path, source, 'Second')!, 'file')
  expect(click(false)?.editing?.comment).toBe('file')
  expect(click(true)?.editing?.comment).toBe('file')
  expect(
    pressedFilePassage({ ...owner, current: () => false }, path, source, selection, target, true),
  ).toBeNull()
})
