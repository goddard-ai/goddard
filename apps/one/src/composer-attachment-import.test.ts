import { expect, test } from 'bun:test'
import type { MessageAttachment, WakuClient } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'
import { createAttachmentVisit, importComposerAttachments } from './composer-attachment-import'

const attachment = { path: '/file', name: 'file', is_dir: false, is_image: false } as MessageAttachment

function fixture() {
  let listener: ((state: 'connected' | 'disconnected') => void) | undefined
  let resolve!: (items: MessageAttachment[]) => void
  let saved = 0
  const state = { connected: true }
  const client = {
    get connected() { return state.connected },
    subscribeConnectionState(next: typeof listener) {
      listener = next
      next?.('connected')
      return () => { listener = undefined }
    },
  } as unknown as WakuClient
  const target = { id: 'draft', incognito: false }
  const store = {
    drafts: { draft: { version: 1, draft: { text: 'typed while selecting', attachments: [] } } },
    setAttachments(_target: typeof target, items: MessageAttachment[]) {
      this.drafts.draft.draft.attachments = items as never[]
    },
    async save() { saved++ },
  } as unknown as ReturnType<typeof createComposerDraftStore>
  const visit = createAttachmentVisit()
  visit.update('task', client, store)
  const load = () => new Promise<MessageAttachment[]>((done) => { resolve = done })
  return { client, target, store, visit, load, finish: () => resolve([attachment]),
    disconnect: () => { state.connected = false; listener?.('disconnected') },
    reconnect: () => { state.connected = true; listener?.('connected') }, saved: () => saved }
}

test('attachment imports preserve current draft edits for the same visit', async () => {
  const f = fixture()
  const result = importComposerAttachments(f.client, f.store, f.target, f.visit.capture(), f.load)
  f.store.drafts.draft!.version++
  f.store.drafts.draft!.draft.text = 'new text'
  f.finish()
  expect(await result).toBe(true)
  expect(f.store.drafts.draft!.draft.text).toBe('new text')
  expect(f.store.drafts.draft!.draft.attachments).toEqual([attachment])
  expect(f.saved()).toBe(1)
})

test('switching away and back fences a delayed attachment result', async () => {
  const f = fixture()
  const result = importComposerAttachments(f.client, f.store, f.target, f.visit.capture(), f.load)
  f.visit.update('another task', f.client, f.store)
  f.visit.update('task', f.client, f.store)
  f.finish()
  expect(await result).toBe(false)
  expect(f.store.drafts.draft!.draft.attachments).toEqual([])
  expect(f.saved()).toBe(0)
})

test('a rejected paste never starts an upload or overwrites the selection', async () => {
  for (const reason of ['offline', 'left']) {
    const f = fixture()
    const current = f.visit.capture()
    if (reason === 'offline') f.disconnect()
    else f.visit.update('other', f.client, f.store)
    let started = false
    const result = importComposerAttachments(f.client, f.store, f.target, current, async () => {
      started = true
      return [attachment]
    })
    if (reason === 'offline') await expect(result).rejects.toThrow('daemon connection changed')
    else expect(await result).toBeFalse()
    expect(started).toBeFalse()
    expect(f.store.drafts.draft!.draft.text).toBe('typed while selecting')
    expect(f.saved()).toBe(0)
  }
})

test('a disconnect and reconnect on the same client fences an import', async () => {
  const f = fixture()
  const result = importComposerAttachments(f.client, f.store, f.target, f.visit.capture(), f.load)
  f.disconnect()
  f.reconnect()
  f.finish()
  await expect(result).rejects.toThrow('The daemon connection changed.')
  expect(f.store.drafts.draft!.draft.attachments).toEqual([])
})

test('privacy, daemon and draft-store changes invalidate a captured visit', () => {
  const f = fixture()
  const same = f.visit.capture()
  f.visit.update('task', f.client, f.store)
  expect(same()).toBe(true)
  f.visit.update('private task', f.client, f.store)
  expect(same()).toBe(false)
  const privateVisit = f.visit.capture()
  f.visit.update('private task', {} as WakuClient, f.store)
  expect(privateVisit()).toBe(false)
  const otherDaemon = f.visit.capture()
  f.visit.update('private task', f.client, {} as ReturnType<typeof createComposerDraftStore>)
  expect(otherDaemon()).toBe(false)
})
