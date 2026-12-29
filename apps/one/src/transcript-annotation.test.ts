import { expect, test } from 'bun:test'
import {
  annotationShortcutBlocked,
  selectedPassage,
  selectedTranscriptQuery,
  pinPassage,
  appendPassageToDraft,
  selectedFilePassage,
  annotationWorkspacePath,
  type TranscriptSelection,
} from './transcript-annotation'
import { annotationQuote, prepareAnnotationSubmission } from './annotation-submission'
import { createComposerDraftStore } from './composer-draft-store'
import type { WakuClient } from '@waku/client'

test('search uses one intact line only when both endpoints belong to the visible transcript', () => {
  const anchorNode = {} as Element
  const focusNode = {} as Element
  const owner = {
    contains: (node: unknown) => node === anchorNode || node === focusNode,
  } as unknown as Element
  const selection = {
    anchorNode,
    focusNode,
    rangeCount: 1,
    isCollapsed: false,
    toString: () => ' café 😀 ',
    removeAllRanges() {},
  }
  expect(selectedTranscriptQuery(selection, owner)).toBe(' café 😀 ')
  expect(selectedTranscriptQuery({ ...selection, anchorNode: {} as Element }, owner)).toBeNull()
  expect(selectedTranscriptQuery({ ...selection, focusNode: {} as Element }, owner)).toBeNull()
  for (const text of ['', 'line one\nline two', 'one\rtwo']) {
    expect(selectedTranscriptQuery({ ...selection, toString: () => text }, owner)).toBeNull()
  }
})

test('pins only one assistant row and retains the exact selected UTF-8 bytes across draft saves', () => {
  const row = { getAttribute: () => 'assistant' }
  const endpoint = (target: unknown) => ({ nodeType: 3, parentElement: { closest: () => target } })
  const owner = { contains: (target: unknown) => target === row } as unknown as HTMLElement
  const text = 'café\n\n😀'
  const selection = {
    anchorNode: endpoint(row),
    focusNode: endpoint(row),
    rangeCount: 1,
    isCollapsed: false,
    toString: () => text,
  } as unknown as TranscriptSelection
  const passage = selectedPassage(selection, owner)!
  const first = pinPassage([], passage, 'why?')
  const next = pinPassage([{ ...first, id: 42 }], passage, 'again')
  expect(next.id).toBe(43)
  expect(next.spans[0]?.row).toBe('message-assistant')
  expect(annotationQuote(JSON.parse(JSON.stringify(next)))).toBe(text)
  expect(selectedPassage({ ...selection, isCollapsed: true }, owner)).toBeNull()
  for (const other of [{}, null]) {
    expect(
      selectedPassage(
        { ...selection, focusNode: endpoint(other) } as unknown as TranscriptSelection,
        owner,
      ),
    ).toBeNull()
  }
})

test('file annotation paths stay relative to the selected workspace', () => {
  expect(annotationWorkspacePath('/repo/sub', '/repo', 'sub/src/a.ts')).toBe('src/a.ts')
  expect(annotationWorkspacePath('/repo/sub/', '/repo/', 'sub/a.ts')).toBe('a.ts')
  expect(annotationWorkspacePath('/repo/sub', '/repo', 'sibling/a.ts')).toBeNull()
  expect(annotationWorkspacePath('/repo/sub', '/repo-other', 'sub/a.ts')).toBeNull()
  expect(annotationWorkspacePath('/repo', '/repo', '../secret')).toBeNull()
  expect(annotationWorkspacePath('/repo', '/repo', '/absolute')).toBeNull()
  expect(annotationWorkspacePath('C:\\Repo\\Sub', 'c:\\repo', 'sub/src/a.ts')).toBe('src/a.ts')
  expect(annotationWorkspacePath('C:\\Repo', 'C:\\', 'Repo/a.ts')).toBe('a.ts')
  expect(annotationWorkspacePath('C:\\repo', 'C:\\repo', 'D:/outside')).toBeNull()
  expect(annotationWorkspacePath('/repo/dir\\name', '/repo', 'dir\\name/a.ts')).toBe('a.ts')
})

test('file selections retain UTF-8 offsets, lines and prompt provenance', () => {
  const passage = selectedFilePassage('src/example.ts', 'α\n😀x\nend', 2, 6)!
  expect(passage.text).toBe('😀x\n')
  expect(passage.file).toEqual({
    path: 'src/example.ts',
    start: 3,
    end: 9,
    start_line: 2,
    end_line: 3,
  })
  const annotation = pinPassage([], passage, 'check this')
  expect(annotation.spans[0]?.row).toBe('file:src/example.ts')
  expect(annotationQuote(annotation)).toBe('😀x\n')
  expect(prepareAnnotationSubmission([annotation], 'Please check').providerPrefix).toContain(
    '@src/example.ts\n> [Selected lines 2-3]',
  )
  expect(selectedFilePassage('x', '😀', 1, 2)).toBeNull()
  expect(selectedFilePassage('x', 'abc', 0, 4)).toBeNull()
  expect(selectedFilePassage('x', 'abc', 1, 1)).toBeNull()
})

test('adding a passage preserves the draft and keeps private annotations in memory', async () => {
  const writes: any[] = []
  const client = {
    request: async (command: any) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  store.edit({ id: 'a' }, 'existing text')
  await appendPassageToDraft(store, { id: 'a' }, { messageId: 'm', text: 'selected' }, 'comment')
  expect(store.drafts.a?.draft.text).toBe('existing text')
  expect(writes[0].changes[0].draft.annotations[0].comment).toBe('comment')
  await appendPassageToDraft(
    store,
    { id: 'private', incognito: true },
    { messageId: 'm', text: 'private text' },
    '',
  )
  expect(store.drafts.private?.draft.annotations).toHaveLength(1)
  expect(writes).toHaveLength(1)
  expect(() =>
    appendPassageToDraft(
      store,
      { id: 'private', incognito: false },
      { messageId: 'm', text: 'wrong owner' },
      '',
    ),
  ).toThrow('privacy changed')
})

test('file annotations for a new task save under the project draft target', async () => {
  const writes: any[] = []
  const client = {
    request: async (command: any) => {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      writes.push(command)
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = { id: 'temporary-task-id', draftProjectId: 'project' }
  store.edit({ id: 'new:project', draftProjectId: 'project' }, 'existing text')
  await appendPassageToDraft(store, task, selectedFilePassage('a.ts', 'test', 0, 4)!, 'note')
  expect(writes[0].changes[0].target).toEqual({ type: 'newSession', projectId: 'project' })
  expect(writes[0].changes[0].draft.annotations[0].file.path).toBe('a.ts')
  expect(store.drafts['new:project']?.draft.text).toBe('existing text')
  expect(store.drafts[task.id]).toBeUndefined()
  await appendPassageToDraft(store, task, selectedFilePassage('b.ts', 'next', 0, 4)!, 'second')
  expect(store.drafts['new:project']?.draft.annotations?.map((item) => item.comment)).toEqual([
    'note',
    'second',
  ])
  const beforePrivate = writes.length
  await appendPassageToDraft(
    store,
    { id: 'other-temporary-id', draftProjectId: 'private-project', incognito: true },
    selectedFilePassage('private.ts', 'secret', 0, 6)!,
    '',
  )
  expect(
    store.drafts['new-private:private-project:other-temporary-id']?.draft.annotations,
  ).toHaveLength(1)
  expect(writes).toHaveLength(beforePrivate)
})

test('Rush owns annotation shortcuts unless another dialog, menu or listbox is open', () => {
  const covered = {} as Element
  const rush = {} as Element
  const dialogs = [{ contains: (owner: Element) => owner === rush }]
  let menu = false
  const root = {
    querySelector: () => (menu ? {} : null),
    querySelectorAll: () => dialogs,
  } as unknown as Document
  expect(annotationShortcutBlocked(covered, root)).toBe(true)
  expect(annotationShortcutBlocked(rush, root)).toBe(false)
  menu = true
  expect(annotationShortcutBlocked(rush, root)).toBe(true)
  menu = false
  dialogs.push({ contains: () => false })
  expect(annotationShortcutBlocked(rush, root)).toBe(true)
  dialogs.length = 0
  expect(annotationShortcutBlocked(covered, root)).toBe(false)
  expect(annotationShortcutBlocked(null, root)).toBe(true)
})

test('matching message IDs in the workspace and Rush cannot share a selected passage', () => {
  const row = () => ({ getAttribute: () => 'same-id' })
  const covered = row()
  const rush = row()
  const endpoint = (target: unknown) => ({ nodeType: 3, parentElement: { closest: () => target } })
  const owner = (row: unknown) =>
    ({ contains: (target: unknown) => target === row }) as unknown as HTMLElement
  const selection = {
    anchorNode: endpoint(rush),
    focusNode: endpoint(rush),
    rangeCount: 1,
    isCollapsed: false,
    toString: () => 'Rush only',
  } as unknown as TranscriptSelection
  expect(selectedPassage(selection, owner(rush))).toMatchObject({
    messageId: 'same-id',
    text: 'Rush only',
  })
  expect(selectedPassage(selection, owner(covered))).toBeNull()
  expect(
    selectedPassage(
      { ...selection, focusNode: endpoint(covered) } as unknown as TranscriptSelection,
      owner(rush),
    ),
  ).toBeNull()
})
