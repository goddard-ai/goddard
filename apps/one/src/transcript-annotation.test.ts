import { expect, test } from 'bun:test'
import {
  selectedPassage,
  pinPassage,
  appendPassageToDraft,
  type TranscriptSelection,
} from './transcript-annotation'
import { annotationQuote } from './annotation-submission'
import { createComposerDraftStore } from './composer-draft-store'
import type { WakuClient } from '@waku/client'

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
