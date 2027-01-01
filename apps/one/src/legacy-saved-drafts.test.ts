import type { WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { expect, test } from 'bun:test'
import { importLegacySavedDrafts, originalDraftHosts } from './legacy-saved-drafts'
import {
  observeDrafts,
  useDraft,
  undoSavedDraft,
  changeSaved,
  readSaved,
  savedDraftKey,
} from './saved-drafts'

function fixture() {
  const records = new Map<string, string>()
  const storage = {
    getItem: (key: string) => records.get(key) ?? null,
    setItem: (key: string, value: string) => records.set(key, value),
  } as unknown as Storage
  const project = crypto.randomUUID(),
    session = crypto.randomUUID()
  const catalog = { projects: [{ id: project }], sessions: [{ id: session, project_id: project }] }
  const row = {
    id: crypto.randomUUID(),
    project_id: project,
    target: { type: 'session', sessionId: session },
    created_at: 123,
    hidden: true,
    draft: {
      text: 'unsent',
      attachments: [{ path: '/tmp/a', mention: 'a', name: 'a', is_dir: false, is_image: false }],
      annotations: [
        {
          id: 1,
          message_id: session,
          spans: [{ row: 'r', index: 0, start: 0, end: 1, text: 'a', block_break: false }],
          comment: 'keep',
        },
      ],
    },
  }
  const fresh = {
    ...row,
    id: crypto.randomUUID(),
    hidden: false,
    target: { type: 'newSession', projectId: project },
  }
  const state = { app_state_version: 1, saved_drafts: [row, fresh] }
  const key = savedDraftKey('local', project, session)
  const next = savedDraftKey('local', project, 'new:' + project)
  return { storage, records, catalog, row, fresh, state, key, next }
}

test('GPUI saved drafts preserve targets, hidden state and rich payloads without modifying source', () => {
  const { storage, catalog, row, fresh, state, key, next } = fixture()
  const before = JSON.stringify(state)
  expect(importLegacySavedDrafts(storage, state, catalog)).toEqual({
    imported: 2,
    failed: 0,
    skipped: 0,
  })
  expect(readSaved(storage, key)[0]).toMatchObject({
    id: row.id,
    created_at: 123,
    draft: row.draft,
    hidden: true,
  })
  expect(readSaved(storage, next)[0]?.id).toBe(fresh.id)
  expect(JSON.stringify(state)).toBe(before)
})
test('reopening preserves One edits and does not resurrect removed entries', () => {
  const { storage, catalog, state, key, next } = fixture()
  importLegacySavedDrafts(storage, state, catalog)
  changeSaved(storage, key, readSaved(storage, key)[0]!, { type: 'edit', text: 'newer' })
  changeSaved(storage, next, readSaved(storage, next)[0]!, { type: 'delete' })
  expect(importLegacySavedDrafts(storage, state, catalog).imported).toBe(0)
  expect(readSaved(storage, key)[0]?.draft.text).toBe('newer')
  expect(readSaved(storage, next)).toEqual([])
})
test('never assigns unconfirmed remote, private, malformed or unrelated records to local composers', () => {
  const { storage, records, catalog, row, fresh } = fixture()
  const state = {
    app_state_version: 1,
    remote_submission_drafts: [fresh],
    saved_drafts: [
      row,
      { ...fresh, target: { type: 'newSession', projectId: crypto.randomUUID() } },
      { ...fresh, target: { type: 'session', sessionId: crypto.randomUUID() } },
      { ...fresh, target: { type: 'deliverable', deliverableId: crypto.randomUUID() } },
      { ...fresh, draft: { annotations: [{ id: 1 }] } },
      { ...fresh, draft: { attachments: [{}] } },
    ],
  }
  expect(
    importLegacySavedDrafts(storage, state, {
      ...catalog,
      sessions: [{ ...catalog.sessions[0]!, incognito: true }],
    }).skipped,
  ).toBe(6)
  expect(() =>
    importLegacySavedDrafts(storage, { ...state, app_state_version: 2 }, catalog),
  ).toThrow()
  expect(records.size).toBe(0)
})
test('partial storage failure retries only the missing slot and failed removal leaves the copy', () => {
  const { storage, catalog, state, key, next, records } = fixture()
  const write = storage.setItem
  storage.setItem = (k, v) => {
    if (k !== key) write(k, v)
  }
  expect(importLegacySavedDrafts(storage, state, catalog).failed).toBe(1)
  expect(readSaved(storage, next)).toHaveLength(1)
  storage.setItem = write
  expect(importLegacySavedDrafts(storage, state, catalog).imported).toBe(1)
  storage.setItem = () => {}
  expect(() => changeSaved(storage, key, readSaved(storage, key)[0]!, { type: 'delete' })).toThrow()
  expect(records.has(key)).toBe(true)
  expect(readSaved(storage, key)).toHaveLength(1)
})

test('confirmed use stays consumed across imports and undo restores exactly one copy', async () => {
  const { storage, state, catalog, row, key } = fixture()
  let refreshes = 0
  const stop = observeDrafts(() => refreshes++)
  try {
    importLegacySavedDrafts(storage, state, catalog)
  } finally {
    stop()
  }
  expect(refreshes).toBe(1)
  const store = createComposerDraftStore({
    request: async ({ type }: { type: string }) => {
      if (type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (type === 'loadComposerDrafts') return { type: 'composerDrafts', drafts: {} }
      return { type: 'ack' }
    },
  } as unknown as WakuClient)
  await store.load()
  const target = { id: row.target.sessionId }
  expect(await useDraft(storage, key, store, target, row.id)).toBe(true)
  expect(store.drafts[target.id]?.draft).toEqual(row.draft)
  expect(importLegacySavedDrafts(storage, state, catalog).imported).toBe(0)
  expect(readSaved(storage, key)).toHaveLength(0)
  await undoSavedDraft(storage, key, store, target, true)?.done
  expect(importLegacySavedDrafts(storage, state, catalog).imported).toBe(0)
  expect(readSaved(storage, key)).toHaveLength(1)
})

const empty = { projects: [], sessions: [] }
test('remote parked messages and interrupted sends become host-scoped drafts, never replayed', () => {
  const { storage, catalog, row, fresh, key } = fixture()
  const host = crypto.randomUUID()
  const remote = { trusted: new Set([host]), catalogs: { [host]: catalog } }
  const interrupted = { ...row, id: crypto.randomUUID(), hidden: false, created_at: 456 }
  const state = {
    app_state_version: 1,
    saved_drafts: [row, fresh],
    remote_submission_drafts: [interrupted, { ...row, hidden: false }],
  }
  const before = JSON.stringify(state)
  const owner = JSON.stringify(['remote', host])
  const remoteKey = savedDraftKey(owner, row.project_id, row.target.sessionId)
  expect(importLegacySavedDrafts(storage, state, empty, remote)).toEqual({
    imported: 3,
    skipped: 1,
    failed: 0,
  })
  expect(readSaved(storage, key)).toEqual([])
  expect(readSaved(storage, remoteKey).map((r) => [r.id, r.hidden])).toEqual([
    [interrupted.id, false],
    [row.id, true],
  ])
  expect(
    readSaved(storage, savedDraftKey(owner, row.project_id, 'new:' + row.project_id))[0]?.id,
  ).toBe(fresh.id)
  changeSaved(storage, remoteKey, readSaved(storage, remoteKey)[0]!, { type: 'delete' })
  expect(importLegacySavedDrafts(storage, state, empty, remote).imported).toBe(0)
  expect(readSaved(storage, remoteKey)).toHaveLength(1)
  expect(JSON.stringify(state)).toBe(before)
})
test('ambiguous project or session ownership cannot expose a draft to another daemon', () => {
  const { storage, records, catalog, state } = fixture()
  const host = crypto.randomUUID(),
    other = crypto.randomUUID()
  const trusted = new Set([host, other])
  expect(
    importLegacySavedDrafts(storage, state, catalog, { trusted, catalogs: { [host]: catalog } })
      .imported,
  ).toBe(0)
  expect(
    importLegacySavedDrafts(storage, state, empty, {
      trusted,
      catalogs: { [host]: catalog, [other]: catalog },
    }).imported,
  ).toBe(0)
  expect(
    importLegacySavedDrafts(storage, state, empty, {
      trusted: new Set(),
      catalogs: { [host]: catalog },
    }).imported,
  ).toBe(0)
  expect(records.size).toBe(0)
})
test('recovery requires an eligible remote session with both IDs in the same trusted catalog', () => {
  const { storage, records, catalog, row, fresh } = fixture()
  const host = crypto.randomUUID(),
    other = crypto.randomUUID()
  const trusted = new Set([host, other])
  const state = { app_state_version: 1, remote_submission_drafts: [row, fresh] }
  for (const [local, catalogs] of [
    [catalog, {}],
    [empty, { [host]: { projects: catalog.projects }, [other]: { sessions: catalog.sessions } }],
    [empty, { [host]: { ...catalog, sessions: [{ ...catalog.sessions[0], incognito: true }] } }],
  ] as const) {
    expect(importLegacySavedDrafts(storage, state, local, { trusted, catalogs }).imported).toBe(0)
  }
  expect(records.size).toBe(0)
})

test('renaming a host retains its draft ownership but changing the endpoint does not', () => {
  const host = {
    id: crypto.randomUUID(),
    name: 'first',
    transport: { kind: 'ssh' as const, destination: 'dev' },
  }
  const changed = { ...host, transport: { ...host.transport, destination: 'other' } }
  const renamed = { ...host, name: 'last' }
  expect([...originalDraftHosts([host], [renamed])]).toEqual([host.id])
  expect(originalDraftHosts([host], [changed]).size).toBe(0)
  expect(originalDraftHosts([host], []).size).toBe(0)
  expect(originalDraftHosts([], [host]).size).toBe(0)
  const direct = {
    ...host,
    transport: { kind: 'direct' as const, address: 'localhost', token: 'test' },
  }
  expect(
    originalDraftHosts(
      [direct],
      [{ ...direct, transport: { ...direct.transport, token: 'other' } }],
    ).size,
  ).toBe(0)
})
test('startup with no parked or interrupted drafts skips host settings and catalog reads', () => {
  const { storage, catalog } = fixture()
  expect(
    importLegacySavedDrafts(storage, { app_state_version: 1 }, catalog, () => {
      throw new Error('unexpected read')
    }),
  ).toEqual({ imported: 0, failed: 0, skipped: 0 })
})

test('a copied preview imports its own saved drafts and deletion markers', () => {
  const { storage, catalog, row, state, key } = fixture()
  const alpha = JSON.stringify(['local', '/alpha'])
  const beta = JSON.stringify(['local', '/beta'])
  const slot = (owner: string) => savedDraftKey(owner, row.project_id, row.target.sessionId)
  importLegacySavedDrafts(storage, state, catalog, undefined, alpha)
  const saved = readSaved(storage, slot(alpha))[0]!
  expect(saved.id).toBe(row.id)
  changeSaved(storage, slot(alpha), saved, { type: 'delete' })
  importLegacySavedDrafts(storage, state, catalog, undefined, beta)
  importLegacySavedDrafts(storage, state, catalog, undefined, alpha)
  expect(readSaved(storage, slot(beta))[0]?.id).toBe(row.id)
  expect(readSaved(storage, slot(alpha))).toEqual([])
  expect(readSaved(storage, key)).toEqual([])
})

test('remote GPUI drafts require the trusted endpoint owner when supplied', () => {
  const { storage, catalog, row, state } = fixture()
  const host = crypto.randomUUID()
  const owners = new Map<string, string>()
  const remote = { trusted: new Set([host]), catalogs: { [host]: catalog }, owners }
  expect(importLegacySavedDrafts(storage, state, empty, remote).imported).toBe(0)
  const keyFor = (owner: string) => savedDraftKey(owner, row.project_id, row.target.sessionId)
  const first = JSON.stringify(['remote-drafts', '/first', 'transport'])
  const second = JSON.stringify(['remote-drafts', '/second', 'transport'])
  owners.set(host, first)
  expect(importLegacySavedDrafts(storage, state, empty, remote).imported).toBe(2)
  const key = keyFor(first)
  changeSaved(storage, key, readSaved(storage, key)[0]!, { type: 'delete' })
  owners.set(host, second)
  expect(importLegacySavedDrafts(storage, state, empty, remote).imported).toBe(2)
  expect(readSaved(storage, keyFor(second))[0]?.id).toBe(row.id)
  expect(readSaved(storage, keyFor(JSON.stringify(['remote', host])))).toEqual([])
})
